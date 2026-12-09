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
const STATE: &str = "/internal/machines/role-state";
const IMAGE: &str = "registry.example.com/quality-data/lake-rustfs/rustfs@sha256:\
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
    .with_signer(Arc::new(Ca::load(&made.cert_pem, &made.key_pem).unwrap()));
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
}
