//! `GET /internal/machines/registry` (quality-sdk decision 0013) end to
//! end: the real use cases on PostgreSQL, a CA made in the test, a fake
//! cluster's machines joined as `/install/join` does, a test manifest's
//! roles told as the agent tells them, and the header as Traefik writes it.
//! The token is in no log line and no audit row. Needs Docker.

use std::sync::Arc;

mod machine_certs;

use application::{MachinesService, RegistryToken, UpdatesService};
use auth_gateway::http::client_cert::ClientCertificates;
use auth_gateway::{MachineRole, MachineState};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use infrastructure::ca::{Ca, X509CertificateReader, DEFAULT_CA_VALIDITY};
use infrastructure::{
    PgAuditRepository, PgMachines, PgMaintenanceStore, RingJoinTokenMint, SystemClock,
};
use machine_certs::{admin, joined, origin, traefik_header};
use serde_json::{json, Value};
use tower::ServiceExt;

#[path = "../../server/src/updates_wiring.rs"]
mod updates_wiring;
use updates_wiring::Store;

const PASSWORD: &str = "registry-password-not-to-be-logged";
const ROLE_SECRET: &str = "shared-secret-not-to-be-logged";
const PATH: &str = "/internal/machines/registry";

fn image(module: &str, d: char) -> String {
    format!(
        "registry.example.com/government-data/{module}/svc@sha256:{}",
        d.to_string().repeat(64)
    )
}

async fn get(app: &axum::Router, cert: &str) -> (StatusCode, Option<String>, Value) {
    let request = Request::builder()
        .uri(PATH)
        .header("x-forwarded-tls-client-cert", traefik_header(&[cert]))
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let cache = response
        .headers()
        .get("cache-control")
        .map(|v| v.to_str().unwrap().to_string());
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        cache,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A role's file as the agent tells it, its mode said or not.
fn file(path: &str, content: &[u8], executable: Option<bool>) -> Value {
    use base64::Engine as _;
    use sha2::{Digest, Sha256};
    let sha256: String = Sha256::digest(content)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let mut f = json!({ "path": path, "sha256": sha256,
        "content_base64": base64::engine::general_purpose::STANDARD.encode(content) });
    if let Some(executable) = executable {
        f["executable"] = json!(executable);
    }
    f
}

#[test]
fn a_machine_of_a_declared_role_gets_the_token_and_its_images_and_none_is_logged() {
    let lines = logging::json_lines("server", || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(scenario());
    });
    let logged = serde_json::to_string(&lines).unwrap();
    assert!(!logged.contains(PASSWORD), "the token was logged");
    assert!(!logged.contains(ROLE_SECRET), "a role secret was logged");
}

#[allow(clippy::too_many_lines)] // one scenario, in order
async fn scenario() {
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
    let app = api::machines::registry::routes(
        machines.clone(),
        updates.clone(),
        certificates,
        api::machines::role_values::RoleSettings::default(),
    );

    // Two test modules name the role `trino-worker`; nothing names
    // `trino-coordinator`.
    let role = |images: Vec<String>| {
        json!({ "name": "trino-worker", "strategy": "one",
        "services": ["runner"], "images": images.clone(),
        "env": { "IMAGE_RUNNER": images[0] } })
    };
    let mut told = role(vec![image("engine-a", 'b'), image("engine-a", 'a')]);
    told["uid"] = json!(1000);
    // Modes as the agent tells them, or, unsaid, a script by its `#!`.
    told["files"] = json!([
        file("compose.yml", b"services: {}\n", None),
        file("compose/drives.sh", b"#!/bin/sh\nexit 0\n", None),
        file("compose/tiers.sh", b"# sourced\n", Some(true)),
        file("compose/notes.sh", b"#!/bin/sh\n", Some(false)),
    ]);
    let modules = serde_json::from_value(json!([
        { "name": "engine-a", "version": "1.0.0",
          "roles": [told.clone()] },
        { "name": "engine-b", "version": "1.0.0",
          "roles": [role(vec![image("engine-a", 'a'), image("engine-b", 'c')])] },
    ]))
    .unwrap();
    updates.set_modules(modules).await.unwrap();
    let secrets =
        application::RoleSecrets([("shared".to_string(), ROLE_SECRET.to_string())].into());
    updates
        .hold_role_secrets("engine-a", [("trino-worker".to_string(), secrets)].into())
        .await
        .unwrap();

    let worker = joined(&machines, MachineRole::TrinoWorker, "worker-1").await;
    let other = joined(&machines, MachineRole::TrinoCoordinator, "coordinator-1").await;
    let (status, _, body) = get(&app, &worker.cert).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "pending: not approved yet");
    assert_eq!(body["reason"], api::machines::registry::PENDING, "{body}");
    for m in machines.list().await.unwrap() {
        machines.approve(&m.id, &admin(), &origin()).await.unwrap();
    }

    let (status, _, body) = get(&app, &worker.cert).await;
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "no token yet: {body}"
    );
    updates
        .hold_registry_token(RegistryToken {
            host: "registry.example.com".into(),
            username: "AWS".into(),
            password: PASSWORD.into(),
            expires_at: chrono::Utc::now() + chrono::Duration::hours(12),
        })
        .unwrap();

    let (status, cache, body) = get(&app, &worker.cert).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(cache.as_deref(), Some("no-store"));
    assert_eq!(body["host"], "registry.example.com");
    assert_eq!(body["username"], "AWS");
    assert_eq!(body["password"], PASSWORD);
    assert!(body["expires_at"].is_string());
    let union = [
        image("engine-a", 'a'),
        image("engine-a", 'b'),
        image("engine-b", 'c'),
    ];
    assert_eq!(body["images"], json!(union), "sorted, each once");
    let names: Vec<_> = body["modules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].clone())
        .collect();
    assert_eq!(names, [json!("engine-a"), json!("engine-b")], "by name");
    assert_eq!(body["modules"][0]["services"], json!(["runner"]));
    // The uid its containers run as, as the agent told it; root's without.
    assert_eq!(body["modules"][0]["uid"], 1000);
    assert_eq!(body["modules"][1]["uid"], 0);
    assert_eq!(body["modules"][0]["version"], "1.0.0");
    let modes: Vec<(String, bool)> = body["modules"][0]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["path"].as_str().unwrap().into(), f["executable"] == true))
        .collect();
    let want = [
        ("compose.yml", false),
        ("compose/drives.sh", true),
        ("compose/tiers.sh", true),
        ("compose/notes.sh", false),
    ];
    let want: Vec<(String, bool)> = want.iter().map(|(p, e)| ((*p).into(), *e)).collect();
    assert_eq!(modes, want);
    assert_eq!(
        body["modules"][0]["secrets"],
        json!({ "shared": ROLE_SECRET })
    );
    assert_eq!(
        body["modules"][0]["env"]["IMAGE_RUNNER"],
        json!(image("engine-a", 'b'))
    );
    // The installation's values for the role, and the machines it resolves
    // (none with a known address here).
    let name = body["modules"][0]["env"]["QD_MACHINE_NAME"].clone();
    assert!(name.is_string(), "{body}");
    assert_eq!(body["modules"][1]["env"]["QD_MACHINE_NAME"], name);
    assert!(body["machines"].is_array());
    assert_eq!(
        body["modules"][1]["secrets"],
        json!({}),
        "engine-b handed none"
    );

    let (status, _, body) = get(&app, &other.cert).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a role no module declares");
    assert!(body.get("password").is_none());
    assert!(body.get("reason").is_none(), "only a pending machine's");

    // A module's every_machine role (quality-sdk decision 0019) goes to
    // every approved machine: the coordinator now gets it alone, the
    // worker gets it beside its role's modules.
    let every = json!({ "name": "every-machine", "every_machine": true, "strategy": "all",
        "services": ["alloy"], "images": [image("observability", 'd')], "uid": 10001 });
    let with_every: serde_json::Value = json!([
        { "name": "engine-a", "version": "1.0.0", "roles": [told] },
        { "name": "observability", "version": "0.1.0", "roles": [every] },
    ]);
    updates
        .set_modules(serde_json::from_value(with_every).unwrap())
        .await
        .unwrap();
    let declared = updates.declared_roles().await.unwrap();
    assert_eq!(
        declared,
        ["trino-worker"],
        "every_machine is no role to join"
    );
    let (status, _, body) = get(&app, &other.cert).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["modules"].as_array().unwrap().len(), 1);
    assert_eq!(body["modules"][0]["name"], "observability");
    assert_eq!(body["modules"][0]["services"], json!(["alloy"]));
    assert_eq!(body["modules"][0]["uid"], 10001);
    let (status, _, body) = get(&app, &worker.cert).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let names: Vec<_> = body["modules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].clone())
        .collect();
    assert_eq!(names, [json!("engine-a"), json!("observability")]);

    let retired = machines
        .list()
        .await
        .unwrap()
        .into_iter()
        .find(|m| m.name == "worker-1")
        .unwrap();
    machines
        .retire(&retired.id, &admin(), &origin())
        .await
        .unwrap();
    let (status, _, body) = get(&app, &worker.cert).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "retired");
    assert!(body.get("reason").is_none(), "retired is not pending");
    assert!(machines
        .list()
        .await
        .unwrap()
        .iter()
        .any(|m| m.state == MachineState::Retired));

    let audited: Vec<(String, String)> = sqlx::query_as(
        "SELECT event_type, action FROM admin_audit_events WHERE action LIKE 'registry:%' ORDER BY occurred_at",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let actions: Vec<&str> = audited.iter().map(|(_, a)| a.as_str()).collect();
    assert!(actions.contains(&"registry:trino-worker"), "{actions:?}");
    assert!(
        actions.contains(&"registry:trino-worker:no-token"),
        "{actions:?}"
    );
    assert!(
        actions.contains(&"registry:trino-coordinator:no-role"),
        "{actions:?}"
    );
    assert!(actions.contains(&"registry:certificate"), "{actions:?}");
    let rows: Vec<String> =
        sqlx::query_scalar("SELECT row_to_json(a)::text FROM admin_audit_events a")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert!(
        rows.iter().all(|r| !r.contains(PASSWORD)),
        "the token was audited"
    );
    assert!(
        rows.iter().all(|r| !r.contains(ROLE_SECRET)),
        "a role secret was audited"
    );
}
