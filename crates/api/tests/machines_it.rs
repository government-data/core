//! Settings → Machines's machines and the join route (0029, 0066 step 3),
//! end to end: the real routes, the real use cases, PostgreSQL, and a CA
//! and signing requests made in each test (no key is kept in the
//! repository). Needs Docker.

mod machines_world;

use application::Acceptance;
use auth_gateway::MachineRole;
use axum::http::StatusCode;
use infrastructure::ca::certificate_info;
use machines_world::*;
use serde_json::{json, Value};

#[tokio::test]
async fn machines_are_managed_with_the_action_and_csrf() {
    let w = world(true, 100).await;
    let admin = sign_in(&w.app, ADMIN).await;
    let user = sign_in(&w.app, USER).await;
    let issue = ("POST", "/machines/join-tokens");
    let worker = Some(json!({ "role": "trino-worker" }));

    let (status, _) = call(&w.app, ("GET", "/machines"), Some((&user, true)), None).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "without admin:ManageMachines"
    );
    let (status, _) = call(&w.app, issue, Some((&user, true)), worker.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = call(&w.app, issue, Some((&admin, false)), worker.clone()).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("csrf_mismatch"))
    );
    let (status, _) = call(&w.app, ("GET", "/machines"), None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let bad_role = Some(json!({ "role": "admin" }));
    let (status, body) = call(&w.app, issue, Some((&admin, true)), bad_role).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body["fields"]["role"].is_string());

    let (status, issued) = call(&w.app, issue, Some((&admin, true)), worker).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(issued["role"].as_str(), Some("trino-worker"));
    assert!(off(issued["expires_at"].as_i64().unwrap(), 3600) < 60);
    let token = issued["token"].as_str().unwrap();
    let (csr, origin) = (good_csr(), origin());
    let joined = w.machines.join(token, "worker-01", &csr, &origin);
    assert!(joined.await.is_ok());

    let (status, list) = call(&w.app, ("GET", "/machines"), Some((&admin, false)), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["can_join"], json!(true));
    let machine = &list["machines"][0];
    assert_eq!(
        (machine["name"].as_str(), machine["state"].as_str()),
        (Some("worker-01"), Some("pending"))
    );
    assert!(machine["cert_serial"].is_string());
    assert!(off(machine["cert_not_after"].as_i64().unwrap(), DAY) < 120);
    let id = machine["id"].as_str().unwrap();

    let to = |verb: &str| format!("/machines/{id}/{verb}");
    let client = Some((&admin, true));
    let drain = to("drain");
    let (status, body) = call(&w.app, ("POST", &drain), client, None).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("transition_not_allowed"))
    );
    for (verb, state) in [
        ("approve", "approved"),
        ("drain", "draining"),
        ("retire", "retired"),
    ] {
        let (status, body) = call(&w.app, ("POST", &to(verb)), client, None).await;
        assert_eq!(
            (status, body["state"].as_str()),
            (StatusCode::OK, Some(state)),
            "{verb}"
        );
    }
    let (status, body) = call(&w.app, ("POST", &to("retire")), client, None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["message"]
        .as_str()
        .is_some_and(|m| m.contains("retired")));
    let unknown = "/machines/00000000-0000-0000-0000-000000000000/approve";
    let (status, _) = call(&w.app, ("POST", unknown), client, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn machines_get_no_join_token_without_a_ca() {
    let w = world(false, 100).await;
    let admin = sign_in(&w.app, ADMIN).await;
    let issue = ("POST", "/machines/join-tokens");
    let worker = Some(json!({ "role": "trino-worker" }));
    let (status, body) = call(&w.app, issue, Some((&admin, true)), worker).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::SERVICE_UNAVAILABLE, Some("no_ca"))
    );
    let (_, list) = call(&w.app, ("GET", "/machines"), Some((&admin, false)), None).await;
    assert_eq!(list["can_join"], json!(false));
}

#[tokio::test]
async fn machines_join_with_a_certificate_the_ca_writes() {
    let w = world(true, 100).await;
    let token = new_token(&w, MachineRole::TrinoWorker).await;
    let (status, body) = join(&w, &token, "worker-01", &good_csr()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["state"], json!("pending"));
    let certificate = body["certificate"].as_str().unwrap();
    let info = certificate_info(certificate).unwrap();
    assert_eq!(info.organization.as_deref(), Some("qd"));
    assert_eq!(info.unit.as_deref(), Some("trino-worker"));
    assert_eq!(info.common_name.as_deref(), Some("worker-01"));
    let serial = body["serial"].as_str().unwrap();
    assert_eq!(info.serial, serial);
    assert_eq!(
        info.not_after.timestamp(),
        body["not_after"].as_i64().unwrap()
    );
    assert!(
        off(info.not_after.timestamp(), DAY) < 120,
        "a worker: 24 hours"
    );
    assert!(body["ca"].as_str().unwrap().contains("BEGIN CERTIFICATE"));
    let presented = auth_gateway::MachineCertificate {
        organization: info.organization.clone(),
        unit: info.unit.clone(),
        common_name: info.common_name.clone(),
        serial: info.serial.clone(),
        not_before: info.not_before.into(),
        not_after: info.not_after.into(),
    };
    let accepted = w.machines.accepts(&presented).await.unwrap();
    assert!(
        matches!(accepted, Acceptance::Accepted(m) if m.cert_serial.as_deref() == Some(serial))
    );

    // A token is used once.
    let (status, used) = join(&w, &token, "worker-02", &good_csr()).await;
    assert_eq!(
        (status, used["code"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("join_refused"))
    );

    // Trino's coordinator takes its certificate only at a restart: a year.
    let trino = new_token(&w, MachineRole::TrinoCoordinator).await;
    let (status, body) = join(&w, &trino, "trino-1", &good_csr()).await;
    assert_eq!(status, StatusCode::CREATED);
    let info = certificate_info(body["certificate"].as_str().unwrap()).unwrap();
    assert_eq!(info.unit.as_deref(), Some("trino-coordinator"));
    assert!(off(info.not_after.timestamp(), 365 * DAY) < 120);
}

#[tokio::test]
async fn machines_are_refused_alike_and_a_bad_request_keeps_the_token() {
    let w = world(true, 100).await;
    let unknown = format!("qdj_{}", "A".repeat(43));
    let (status, unknown) = join(&w, &unknown, "worker-01", &good_csr()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let expired = new_token(&w, MachineRole::TrinoWorker).await;
    let past = "UPDATE join_tokens SET expires_at = now() - interval '1 second'";
    sqlx::query(past).execute(&w.pool).await.unwrap();
    let (status, body) = join(&w, &expired, "worker-01", &good_csr()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let same = |v: &Value| (v["code"].clone(), v["message"].clone());
    assert_eq!(same(&body), same(&unknown), "no oracle");

    let token = new_token(&w, MachineRole::TrinoWorker).await;
    let p384 = csr(&rcgen::PKCS_ECDSA_P384_SHA384);
    for bad in [p384.as_str(), "not a request"] {
        let (status, body) = join(&w, &token, "worker-01", bad).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(body["fields"]["csr"].is_string());
    }
    let (status, body) = join(&w, &token, "Worker_01", &good_csr()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body["fields"]["name"].is_string());
    let (status, _) = join(&w, &token, "worker-01", &good_csr()).await;
    assert_eq!(status, StatusCode::CREATED, "the token was still unused");

    let other = new_token(&w, MachineRole::TrinoWorker).await;
    let (status, body) = join(&w, &other, "worker-01", &good_csr()).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("name_taken"))
    );
    let (status, _) = join(&w, &other, "worker-02", &good_csr()).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "a name taken leaves the token unused"
    );

    let huge = "A".repeat(api::machines::join::JOIN_BODY_LIMIT);
    let (status, _) = join(&w, &other, "worker-03", &huge).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn machines_cannot_join_without_a_ca_nor_too_often() {
    let w = world(false, 2).await;
    let token = format!("qdj_{}", "A".repeat(43));
    for _ in 0..2 {
        let (status, _) = join(&w, &token, "worker-01", &good_csr()).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    }
    let (status, body) = join(&w, &token, "worker-01", &good_csr()).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::TOO_MANY_REQUESTS, Some("too_many_attempts"))
    );
}

#[tokio::test]
async fn a_module_role_s_command_names_its_role_alone() {
    let w = world(true, 100).await;
    let admin = sign_in(&w.app, ADMIN).await;
    let issue = ("POST", "/machines/join-tokens");
    let body = Some(json!({ "role": "lake-replica" }));
    let (status, issued) = call(&w.app, issue, Some((&admin, true)), body).await;
    assert_eq!(status, StatusCode::CREATED);
    let command = issued["install"]["command"].as_str().unwrap();
    assert!(command.contains("--role lake-replica "), "{command}");
    assert!(!command.contains("--drive") && !command.contains("--name"));
    assert!(issued.get("pool").is_none() && issued.get("node").is_none());
}

/// Settings → Lake's pools (core decisions 0108, 0110): none before the
/// lake moved into pools, and nothing taken out then; once moved, listed
/// with what the lake says (the move's pool first), the main pool and
/// unformed ones refused, a formed pool's decommission asked of the lake
/// (an adapter that does not serve pools says so), all behind the action
/// and CSRF.
#[tokio::test]
async fn lake_pools_are_listed_and_only_a_formed_one_is_taken_out() {
    let w = world(true, 100).await;
    let admin = sign_in(&w.app, ADMIN).await;
    let user = sign_in(&w.app, USER).await;
    let pools = ("GET", "/lake/pools");
    let (status, _) = call(&w.app, pools, Some((&user, false)), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = call(&w.app, pools, Some((&admin, false)), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["pools"], json!([]));
    assert_eq!(body["lake_error"], Value::Null, "{body}");

    let main = ("POST", "/lake/pools/main/decommission");
    let (status, body) = call(&w.app, main, Some((&admin, false)), None).await;
    assert_eq!(body["code"].as_str(), Some("csrf_mismatch"), "{status}");
    let (status, body) = call(&w.app, main, Some((&admin, true)), None).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("lake_pool_main"))
    );
    // Before the move there is no pool to take out.
    let unknown = ("POST", "/lake/pools/nope/decommission");
    let (status, body) = call(&w.app, unknown, Some((&admin, true)), None).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("lake_not_moved"))
    );

    sqlx::query(
        "INSERT INTO lake_pool_plans (name, nodes, defined_by, defined_at) VALUES \
         ('first', ARRAY['lake-p1','lake-p2','lake-p3','lake-p4'], gen_random_uuid(), now()), \
         ('waits', ARRAY['lake-r1','lake-r2','lake-r3','lake-r4'], gen_random_uuid(), now()), \
         ('more', ARRAY['lake-q1','lake-q2','lake-q3','lake-q4'], gen_random_uuid(), now())",
    )
    .execute(&w.pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE lake_pool_plans SET formed_at = now(), drives = 1 WHERE name IN ('first', 'more')",
    )
    .execute(&w.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO lake_moves (pool, state, started_by, started_at, updated_at, switched_at) \
         VALUES ('first', 'done', gen_random_uuid(), now(), now(), now())",
    )
    .execute(&w.pool)
    .await
    .unwrap();
    let unknown = ("POST", "/lake/pools/nope/decommission");
    let (status, _) = call(&w.app, unknown, Some((&admin, true)), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let waits = ("POST", "/lake/pools/waits/decommission");
    let (status, body) = call(&w.app, waits, Some((&admin, true)), None).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("lake_pool_not_formed"))
    );
    let more = ("POST", "/lake/pools/more/decommission");
    let (status, body) = call(&w.app, more, Some((&admin, true)), None).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("lake_refused")),
        "{body}"
    );
    let remove = ("POST", "/lake/pools/more/remove");
    let (status, body) = call(&w.app, remove, Some((&admin, true)), None).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("lake_refused")),
        "{body}"
    );

    let (_, body) = call(&w.app, pools, Some((&admin, false)), None).await;
    // The adapter served here predates pools: the page says why it lacks them.
    let said = body["lake_error"].as_str().unwrap_or_default();
    assert!(said.contains("not served"), "{body}");
    let phases: Vec<(&str, &str)> = body["pools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["name"].as_str().unwrap(), p["phase"].as_str().unwrap()))
        .collect();
    assert_eq!(
        phases,
        [
            ("first", "formed"),
            ("waits", "waiting"),
            ("more", "formed")
        ]
    );
    let (_, list) = call(&w.app, ("GET", "/machines"), Some((&admin, false)), None).await;
    let plans = list["lake_pools"].as_array().unwrap();
    let more = plans.iter().find(|p| p["name"] == "more").unwrap();
    assert_eq!(more["decommission_started_at"], Value::Null);
    assert_eq!(more["removed_at"], Value::Null);
}

/// Settings → Lake's replication card (a lake not on DRBD) asks `GET
/// /lake/replication`: routed (it was left out of the router with the DRBD
/// replica, so the page's call answered 404), behind the action.
#[tokio::test]
async fn the_lake_s_replication_is_routed_behind_the_action() {
    let w = world(true, 100).await;
    let admin = sign_in(&w.app, ADMIN).await;
    let user = sign_in(&w.app, USER).await;
    let replication = ("GET", "/lake/replication");
    let (status, _) = call(&w.app, replication, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = call(&w.app, replication, Some((&user, false)), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = call(&w.app, replication, Some((&admin, false)), None).await;
    assert_ne!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(
        status == StatusCode::OK || body["code"].as_str() == Some("no_lake_admin"),
        "{status} {body}"
    );
}
