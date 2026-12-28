//! A release reaching the joined machines (gap 5 of the update tests)
//! end to end: a lake machine asks its role's revision at `GET
//! /internal/machines/role-state`, the registry's answer carries the same
//! one, the machine reports what it runs, and the update agent reads at
//! `GET /updater/v1/machines/rollout` where each machine stands: updating
//! until it reports the revision healthy, failed when a module is not,
//! updating again when the installed modules change. Needs Docker.

use std::sync::Arc;

mod machine_certs;

use application::{Installed, MachinesService, RegistryToken, UpdatesService};
use auth_gateway::http::client_cert::ClientCertificates;
use auth_gateway::{MachineRole, MachineState};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use infrastructure::ca::{Ca, X509CertificateReader, DEFAULT_CA_VALIDITY};
use infrastructure::{
    PgAuditRepository, PgMachines, PgMaintenanceStore, RingJoinTokenMint, SystemClock,
};
use machine_certs::{admin, csr, joined, key, origin, traefik_header};
use serde_json::{json, Value};
use tower::ServiceExt;

#[path = "../../server/src/updates_wiring.rs"]
mod updates_wiring;
use updates_wiring::Store;

const ROLLOUT: &str = "/updater/v1/machines/rollout";
const NODE_BIN: &str = "/internal/machines/qd-node";
/// The qd-node this core serves, made up.
const NODE: &[u8] = b"an invented qd-node";
const STATE: &str = "/internal/machines/role-state";
const IMAGE: &str = "registry.example.com/government-data/lake-rustfs/rustfs@sha256:\
aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

async fn call(
    app: &axum::Router,
    method: &str,
    path: &str,
    cert: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("x-forwarded-tls-client-cert", traefik_header(&[cert]))
        .header("content-type", "application/json")
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[allow(clippy::too_many_lines)] // one scenario, in order
#[tokio::test]
async fn a_machine_reports_the_revision_it_runs_and_the_agent_reads_where_it_stands() {
    let db = testkit::spawn_test_db().await;
    let pool = db.pool.clone();
    let made = Ca::create("test", DEFAULT_CA_VALIDITY).unwrap();
    let machines = MachinesService::new(
        Arc::new(PgMachines::new(pool.clone())),
        Arc::new(RingJoinTokenMint::new()),
        Arc::new(PgAuditRepository::new(pool.clone())),
        Arc::new(SystemClock),
    )
    .with_signer(Arc::new(Ca::load(&made.cert_pem, &made.key_pem).unwrap()))
    .with_install(
        Arc::new(infrastructure::EmbeddedInstallFiles::new(Some(&made.cert_pem)).unwrap()),
        "https://qd.example",
    )
    .with_join_agent(
        Some("qd-master"),
        Some(application::NodeBinary {
            bytes: Arc::new(NODE.to_vec()),
            sha256: infrastructure::machines::sha256_hex(NODE),
        }),
    );
    let updates = UpdatesService::new(Arc::new(Store(PgMaintenanceStore::new(pool.clone()))));
    let certificates = ClientCertificates::trusting(Arc::new(X509CertificateReader));
    let app =
        api::updater_v1_rollout::routes(updates.clone(), machines.clone(), certificates.clone())
            .merge(api::machines::registry::routes(
                machines.clone(),
                updates.clone(),
                certificates,
                api::machines::role_values::RoleSettings::default(),
            ));
    let module = |version: &str| -> Vec<application::InstalledModule> {
        serde_json::from_value(json!([{ "name": "lake-rustfs", "version": version,
            "roles": [{ "name": "lake", "strategy": "all", "services": ["rustfs", "gate"],
                        "images": [IMAGE], "env": { "IMAGE_RUSTFS": IMAGE } }] }]))
        .unwrap()
    };
    updates.set_modules(module("0.7.0")).await.unwrap();
    updates
        .hold_registry_token(RegistryToken {
            host: "registry.example.com".into(),
            username: "AWS".into(),
            password: "registry-password".into(),
            expires_at: chrono::Utc::now() + chrono::Duration::hours(12),
        })
        .unwrap();
    let Installed::Signed { certificate, .. } = machines
        .install_updater("updater", &csr(&key()), None, &origin())
        .await
        .unwrap()
    else {
        panic!("signed");
    };
    let agent = certificate.pem;
    let lake_1 = joined(&machines, MachineRole::Lake, "lake-1").await;
    let worker = joined(&machines, MachineRole::TrinoWorker, "worker-1").await;
    for m in machines.list().await.unwrap() {
        if m.state == MachineState::Pending {
            machines.approve(&m.id, &admin(), &origin()).await.unwrap();
        }
    }

    let (status, body) = call(&app, "GET", ROLLOUT, &agent, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let listed = body["machines"].as_array().unwrap();
    assert_eq!(listed.len(), 1, "no module declares trino-worker: {body}");
    assert_eq!(listed[0]["name"], "lake-1");
    assert_eq!(listed[0]["state"], "offline", "never called");
    let (status, _) = call(&app, "GET", ROLLOUT, &lake_1.cert, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a machine's certificate");

    let (status, body) = call(&app, "GET", STATE, &lake_1.cert, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let revision = body["revision"].as_str().unwrap().to_string();
    assert_eq!(revision.len(), 64);
    // The revoked certificates are always said, empty when none (sdk
    // decision 0034, amendment of 2026-12-10).
    assert_eq!(body["revoked"], json!([]), "{body}");
    assert_eq!(body["revoked_before"], json!([]), "{body}");
    // The same lists on their own, for the master's node (third amendment).
    let (status, alone) = call(
        &app,
        "GET",
        "/internal/machines/revoked",
        &worker.cert,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{alone}");
    assert_eq!(alone, json!({ "revoked": [], "revoked_before": [] }));
    let (_, body) = call(&app, "GET", STATE, &worker.cert, None).await;
    assert_eq!(body["revision"], Value::Null, "no module declares its role");
    let (_, grant) = call(
        &app,
        "GET",
        "/internal/machines/registry",
        &lake_1.cert,
        None,
    )
    .await;
    assert_eq!(
        grant["revision"],
        revision.as_str(),
        "the registry says the same"
    );
    let names = |v: &Value| -> Vec<String> {
        let mut n: Vec<String> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["names"][0].as_str().unwrap().to_string())
            .collect();
        n.sort();
        n
    };
    let (_, state) = call(&app, "GET", STATE, &lake_1.cert, None).await;
    assert_eq!(
        state["machines"], grant["machines"],
        "the registry's machines"
    );
    assert_eq!(names(&state["machines"]), ["worker-1"], "{state}");
    // A machine joined later: the others' names follow at once, the
    // revision (what the update agent waits for) does not move.
    joined(&machines, MachineRole::TrinoWorker, "worker-2").await;
    for m in machines.list().await.unwrap() {
        if m.state == MachineState::Pending {
            machines.approve(&m.id, &admin(), &origin()).await.unwrap();
        }
    }
    let (_, state) = call(&app, "GET", STATE, &lake_1.cert, None).await;
    assert_eq!(
        names(&state["machines"]),
        ["worker-1", "worker-2"],
        "{state}"
    );
    assert_eq!(state["revision"], revision.as_str());
    let (_, state) = call(&app, "GET", STATE, &worker.cert, None).await;
    assert_eq!(
        names(&state["machines"]),
        ["lake-1", "worker-2"],
        "a worker learns the other"
    );
    let (_, body) = call(&app, "GET", ROLLOUT, &agent, None).await;
    assert_eq!(
        body["machines"][0]["state"], "updating",
        "asks, has not reported"
    );

    let report = |state: &str, revision: &str| {
        json!({ "revision": revision, "modules": [{ "name": "lake-rustfs", "state": state,
            "detail": (state == "unhealthy").then_some("gate is restarting"),
            "logs": "Last lines of lake-rustfs-gate-1 (restarting):\nfatal: no certificate" }] })
    };
    let (status, _) = call(
        &app,
        "PUT",
        STATE,
        &lake_1.cert,
        Some(json!({ "revision": "x" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = call(
        &app,
        "PUT",
        STATE,
        &lake_1.cert,
        Some(report("healthy", &revision)),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = call(&app, "GET", ROLLOUT, &agent, None).await;
    assert_eq!(body["machines"][0]["state"], "current", "{body}");
    assert_eq!(body["machines"][0]["required"], true);
    assert!(
        body["machines"][0].get("logs").is_none(),
        "healthy: no lines"
    );
    assert!(
        body["machines"][0].get("clock").is_none(),
        "a report without its clock: none"
    );
    // Its clock (2026-12-24): 70 s behind the core's, its time service
    // not synchronised.
    let mut behind = report("healthy", &revision);
    let sent = chrono::Utc::now().timestamp_millis() - 70_000;
    behind["clock"] = json!({ "unix_ms": sent, "synchronized": false });
    let (status, _) = call(&app, "PUT", STATE, &lake_1.cert, Some(behind)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = call(&app, "GET", ROLLOUT, &agent, None).await;
    let clock = &body["machines"][0]["clock"];
    let offset = clock["offset_ms"].as_i64().unwrap();
    assert!((-75_000..=-69_000).contains(&offset), "{clock}");
    assert_eq!(clock["synchronized"], false, "{clock}");
    assert!(clock["reported_at"].is_string(), "{clock}");

    // A new release: the revision changes, the machine is updating again.
    updates.set_modules(module("0.7.1")).await.unwrap();
    let (_, body) = call(&app, "GET", ROLLOUT, &agent, None).await;
    assert_eq!(body["machines"][0]["state"], "updating", "{body}");
    let (_, now) = call(&app, "GET", STATE, &lake_1.cert, None).await;
    let next = now["revision"].as_str().unwrap().to_string();
    assert_ne!(next, revision);
    call(
        &app,
        "PUT",
        STATE,
        &lake_1.cert,
        Some(report("unhealthy", &next)),
    )
    .await;
    let (_, body) = call(&app, "GET", ROLLOUT, &agent, None).await;
    assert_eq!(body["machines"][0]["state"], "failed", "{body}");
    assert_eq!(
        body["machines"][0]["detail"],
        "lake-rustfs: gate is restarting"
    );
    assert_eq!(
        body["machines"][0]["logs"],
        "Last lines of lake-rustfs-gate-1 (restarting):\nfatal: no certificate",
        "a failed machine's lines, for the outcome"
    );

    // Its qd-node (gap 6): the core offers the one it serves, over the
    // machine's certificate; a qd-node that replaces itself is updating
    // until it runs it, and failed when it did not take over there.
    let offered = infrastructure::machines::sha256_hex(NODE);
    let (_, state) = call(&app, "GET", STATE, &lake_1.cert, None).await;
    assert_eq!(state["node"]["sha256"], offered.as_str(), "{state}");
    let (status, _) = call(&app, "GET", NODE_BIN, &lake_1.cert, None).await;
    assert_eq!(status, StatusCode::OK);
    let bytes = binary(&app, &lake_1.cert).await;
    assert_eq!(bytes, NODE, "the binary whose SHA-256 the answer names");
    let anonymous = Request::builder()
        .uri(NODE_BIN)
        .body(Body::empty())
        .unwrap();
    let status = app.clone().oneshot(anonymous).await.unwrap().status();
    assert!(status.is_client_error(), "no certificate: {status}");
    let with_node = |sha: &str, failed: Option<&str>| {
        let mut r = report("healthy", &next);
        r["node"] = json!({ "version": "0.1.0+t", "sha256": sha, "self_update": true });
        if let Some(f) = failed {
            r["node"]["failed"] =
                json!({ "sha256": f, "reason": "it started 2 times without saying it was ready" });
        }
        r
    };
    let old = "a".repeat(64);
    call(
        &app,
        "PUT",
        STATE,
        &lake_1.cert,
        Some(with_node(&old, None)),
    )
    .await;
    let (_, body) = call(&app, "GET", ROLLOUT, &agent, None).await;
    let m = &body["machines"][0];
    assert_eq!(
        m["state"], "updating",
        "an older qd-node that replaces itself: {body}"
    );
    assert_eq!(m["node"]["version"], "0.1.0+t");
    assert_eq!(m["node_offered"], offered.as_str());
    call(
        &app,
        "PUT",
        STATE,
        &lake_1.cert,
        Some(with_node(&offered, None)),
    )
    .await;
    let (_, body) = call(&app, "GET", ROLLOUT, &agent, None).await;
    assert_eq!(body["machines"][0]["state"], "current", "{body}");
    call(
        &app,
        "PUT",
        STATE,
        &lake_1.cert,
        Some(with_node(&old, Some(&offered))),
    )
    .await;
    let (_, body) = call(&app, "GET", ROLLOUT, &agent, None).await;
    assert_eq!(body["machines"][0]["state"], "failed", "{body}");
    let detail = body["machines"][0]["detail"].as_str().unwrap();
    assert!(
        detail.contains("its qd-node did not take the core's"),
        "{detail}"
    );
}

/// The qd-node's bytes, as the machine downloads them.
async fn binary(app: &axum::Router, cert: &str) -> Vec<u8> {
    let request = Request::builder()
        .uri(NODE_BIN)
        .header("x-forwarded-tls-client-cert", traefik_header(&[cert]))
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap()
        .to_vec()
}

/// `qd renew` (2026-12-11): the update agent asks every machine to renew;
/// a joined machine's `role-state` and the master's node's `revoked` carry
/// the request until the machine renews; one in its grace is not asked.
#[allow(clippy::too_many_lines)] // one scenario, in order
#[tokio::test]
async fn the_agent_asks_the_machines_to_renew_and_one_in_its_grace_is_left() {
    const RENEW: &str = "/updater/v1/machines/renew";
    let db = testkit::spawn_test_db().await;
    let pool = db.pool.clone();
    let made = Ca::create("test", DEFAULT_CA_VALIDITY).unwrap();
    let machines = MachinesService::new(
        Arc::new(PgMachines::new(pool.clone())),
        Arc::new(RingJoinTokenMint::new()),
        Arc::new(PgAuditRepository::new(pool.clone())),
        Arc::new(SystemClock),
    )
    .with_signer(Arc::new(Ca::load(&made.cert_pem, &made.key_pem).unwrap()));
    let updates = UpdatesService::new(Arc::new(Store(PgMaintenanceStore::new(pool.clone()))));
    let certificates = ClientCertificates::trusting(Arc::new(X509CertificateReader));
    let app =
        api::updater_v1_rollout::routes(updates.clone(), machines.clone(), certificates.clone())
            .merge(api::machines::registry::routes(
                machines.clone(),
                updates.clone(),
                certificates.clone(),
                api::machines::role_values::RoleSettings::default(),
            ))
            .merge(api::machines::renew::routes(machines.clone(), certificates));
    let module: Vec<application::InstalledModule> = serde_json::from_value(json!([{
        "name": "lake-rustfs", "version": "0.7.0",
        "roles": [{ "name": "lake", "strategy": "all", "services": ["rustfs"],
                    "images": [IMAGE], "env": { "IMAGE_RUSTFS": IMAGE } }] }]))
    .unwrap();
    updates.set_modules(module).await.unwrap();
    let Installed::Signed { certificate, .. } = machines
        .install_updater("updater", &csr(&key()), None, &origin())
        .await
        .unwrap()
    else {
        panic!("signed");
    };
    let agent = certificate.pem;
    let lake_1 = joined(&machines, MachineRole::Lake, "lake-1").await;
    let lake_2 = joined(&machines, MachineRole::Lake, "lake-2").await;
    for m in machines.list().await.unwrap() {
        if m.state == MachineState::Pending {
            machines.approve(&m.id, &admin(), &origin()).await.unwrap();
        }
    }
    // lake-1 asks and reports; lake-2 never called: offline.
    let (_, state) = call(&app, "GET", STATE, &lake_1.cert, None).await;
    let revision = state["revision"].as_str().unwrap().to_string();
    assert!(state.get("renew").is_none(), "{state}");
    let report = json!({ "revision": revision,
        "modules": [{ "name": "lake-rustfs", "state": "healthy" }] });
    let (status, _) = call(&app, "PUT", STATE, &lake_1.cert, Some(report)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, _) = call(&app, "POST", RENEW, &lake_1.cert, Some(json!({}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a machine's certificate");
    let (status, body) = call(&app, "POST", RENEW, &agent, Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let line = |body: &Value, name: &str| -> Value {
        body["machines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"] == name)
            .cloned()
            .unwrap_or_else(|| panic!("{name} in {body}"))
    };
    assert_eq!(line(&body, "updater")["renewal"], "agent", "{body}");
    assert_eq!(line(&body, "lake-1")["renewal"], "asked", "{body}");
    assert!(line(&body, "lake-1")["requested_at"].is_string());
    assert_eq!(line(&body, "lake-2")["renewal"], "offline", "{body}");
    let before = line(&body, "lake-1")["serial"].clone();

    let (_, state) = call(&app, "GET", STATE, &lake_1.cert, None).await;
    let asked = state["renew"].as_str().expect("renew asked").to_string();
    assert!(asked.parse::<u64>().is_ok(), "{asked}");
    let (_, alone) = call(
        &app,
        "GET",
        "/internal/machines/revoked",
        &lake_1.cert,
        None,
    )
    .await;
    assert_eq!(alone["renew"], asked.as_str(), "{alone}");

    // lake-1 renews: the request is done; its new certificate, once used,
    // leaves the one before in its grace.
    let new_key = key();
    let request = Request::post("/internal/machines/renew")
        .header(
            "x-forwarded-tls-client-cert",
            traefik_header(&[&lake_1.cert]),
        )
        .header("content-type", "application/json")
        .body(Body::from(json!({ "csr": csr(&new_key) }).to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let renewed: Value = serde_json::from_slice(&bytes).unwrap();
    let new_cert = renewed["certificate"].as_str().unwrap().to_string();
    let (_, body) = call(&app, "GET", RENEW, &agent, None).await;
    assert_eq!(line(&body, "lake-1")["renewal"], "none", "{body}");
    assert!(line(&body, "lake-1")["next_serial"].is_string(), "{body}");
    let (_, state) = call(&app, "GET", STATE, &new_cert, None).await;
    assert!(state.get("renew").is_none(), "{state}");
    let (_, body) = call(&app, "GET", RENEW, &agent, None).await;
    assert_ne!(line(&body, "lake-1")["serial"], before, "promoted: {body}");
    assert_eq!(line(&body, "lake-1")["renewal"], "grace", "{body}");
    assert!(line(&body, "lake-1")["grace_until"].is_string());

    // Asked again within the grace: lake-1 is left as it is.
    let (_, body) = call(&app, "POST", RENEW, &agent, Some(json!({}))).await;
    assert_eq!(line(&body, "lake-1")["renewal"], "grace", "{body}");
    let (_, state) = call(&app, "GET", STATE, &new_cert, None).await;
    assert!(state.get("renew").is_none(), "{state}");
    drop(lake_2);
}
