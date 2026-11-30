//! A role's critical volume backed up on its machines (quality-sdk decision
//! 0020) end to end: the update agent asks with its certificate, the lake
//! machine sees the request in its registry answer and reports with its
//! own, and the agent reads `checked` only once every approved machine of
//! the role did. Asked twice, the same request; another certificate is
//! refused. Needs Docker.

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

const BACKUPS: &str = "/updater/v1/modules/lake-rustfs/role-backups";
const ID: &str = "20261130T120000Z";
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

fn checked() -> Value {
    json!({ "state": "checked",
        "volumes": [{ "volume": "rustfs-data", "bytes": 4096, "sha256": "ab".repeat(32) }] })
}

#[allow(clippy::too_many_lines)] // one scenario, in order
#[tokio::test]
async fn the_lake_machines_dump_and_the_agent_reads_checked_once_all_reported() {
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
    let app = api::updater_v1_role_backups::routes(
        updates.clone(),
        machines.clone(),
        certificates.clone(),
    )
    .merge(api::machines::registry::routes(
        machines.clone(),
        updates.clone(),
        certificates,
        api::machines::role_values::RoleSettings::default(),
    ));
    let modules = serde_json::from_value(json!([{ "name": "lake-rustfs", "version": "0.7.0",
        "roles": [{ "name": "lake", "strategy": "all", "services": ["rustfs", "gate"],
                    "images": [IMAGE], "env": { "IMAGE_RUSTFS": IMAGE } }] }]))
    .unwrap();
    updates.set_modules(modules).await.unwrap();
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
    let lake_2 = joined(&machines, MachineRole::Lake, "lake-2").await;
    for m in machines.list().await.unwrap() {
        if m.state == MachineState::Pending {
            machines.approve(&m.id, &admin(), &origin()).await.unwrap();
        }
    }

    let request = json!({ "id": ID, "volumes": [
        { "role": "lake", "service": "rustfs", "path": "/data", "volume": "rustfs-data" }] });
    let (status, body) = call(&app, "POST", BACKUPS, &agent, Some(request.clone())).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, _) = call(&app, "POST", BACKUPS, &lake_1.cert, Some(request.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a machine's certificate");
    let bad = json!({ "id": ID, "volumes": [
        { "role": "lake", "service": "admin", "path": "/data", "volume": "x" }] });
    let (status, _) = call(&app, "POST", BACKUPS, &agent, Some(bad)).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a service the role does not list"
    );

    let outcome = format!("{BACKUPS}/{ID}");
    let (status, body) = call(&app, "GET", &outcome, &agent, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "pending");
    assert_eq!(body["machines"].as_array().unwrap().len(), 2, "{body}");

    let (status, body) = call(
        &app,
        "GET",
        "/internal/machines/registry",
        &lake_1.cert,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["role_backups"],
        json!([{ "module": "lake-rustfs", "id": ID,
                 "volumes": [{ "service": "rustfs", "path": "/data", "volume": "rustfs-data" }] }])
    );
    let report = format!("/internal/machines/role-backups/lake-rustfs/{ID}");
    let (status, body) = call(&app, "PUT", &report, &lake_1.cert, Some(checked())).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (_, body) = call(
        &app,
        "GET",
        "/internal/machines/registry",
        &lake_1.cert,
        None,
    )
    .await;
    assert_eq!(body["role_backups"], json!([]), "reported: asked no more");
    let (status, _) = call(
        &app,
        "PUT",
        &report,
        &lake_2.cert,
        Some(json!({ "state": "odd" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let old = "/internal/machines/role-backups/lake-rustfs/old";
    let (status, _) = call(&app, "PUT", old, &lake_2.cert, Some(checked())).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "an id not held");

    // Asked twice: the same request, lake-1's report kept.
    let (status, _) = call(&app, "POST", BACKUPS, &agent, Some(request)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = call(&app, "GET", &outcome, &agent, None).await;
    assert_eq!(body["state"], "pending", "lake-2 still to report");
    let (status, _) = call(&app, "PUT", &report, &lake_2.cert, Some(checked())).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = call(&app, "GET", &outcome, &agent, None).await;
    assert_eq!(body["state"], "checked", "{body}");
    assert_eq!(body["machines"][0]["volumes"][0]["bytes"], 4096);

    let failed = json!({ "state": "failed", "error": "not enough free space" });
    let (status, _) = call(&app, "PUT", &report, &lake_2.cert, Some(failed)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = call(&app, "GET", &outcome, &agent, None).await;
    assert_eq!(body["state"], "failed", "{body}");
    let (status, _) = call(&app, "GET", &format!("{BACKUPS}/other"), &agent, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
