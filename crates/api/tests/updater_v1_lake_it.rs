//! `GET /updater/v1/lake` (quality-sdk decision 0019, Open 1): the main
//! lake's values for a module of the master, `null` until a machine of
//! role `lake` is approved, then its name, gate and the warehouse; for the
//! update agent's certificate alone. And `GET /updater/v1/machines`, the
//! names a master module resolves, for it alone too. Needs Docker.

use std::sync::Arc;

mod machine_certs;

use application::{Installed, MachinesService, UpdatesService};
use auth_gateway::http::client_cert::ClientCertificates;
use auth_gateway::MachineRole;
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

async fn get(app: &axum::Router, cert: &str) -> (StatusCode, Value) {
    get_at(app, "/updater/v1/lake", cert).await
}

async fn get_at(app: &axum::Router, uri: &str, cert: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .uri(uri)
        .header("x-forwarded-tls-client-cert", traefik_header(&[cert]))
        .body(Body::empty())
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

#[tokio::test]
async fn the_agent_reads_the_lake_s_values_once_a_lake_machine_is_approved() {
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
    let settings = api::machines::role_values::RoleSettings {
        warehouse: "qd-tenant-platform".into(),
        ..Default::default()
    };
    let app = api::machines::registry::routes(machines.clone(), updates, certificates, settings);
    let Installed::Signed { certificate, .. } = machines
        .install_updater("updater", &csr(&key()), None, &origin())
        .await
        .unwrap()
    else {
        panic!("signed");
    };
    let agent = certificate.pem;

    let (status, body) = get(&app, &agent).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "values": null }), "no lake machine yet");

    let lake = joined(&machines, MachineRole::Lake, "lake-1").await;
    let (_, body) = get(&app, &agent).await;
    assert_eq!(body["values"], Value::Null, "joined, not approved");
    let all = machines.list().await.unwrap();
    let lake_1 = all.iter().find(|m| m.name == "lake-1").unwrap();
    machines
        .approve(&lake_1.id, &admin(), &origin())
        .await
        .unwrap();
    let (status, body) = get(&app, &agent).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["values"],
        json!({ "QD_LAKE_NAME": "lake-1", "QD_LAKE_GATE": "lake-1:443",
                "QD_LAKE_WAREHOUSE": "qd-tenant-platform" })
    );

    let (status, _) = get(&app, &lake.cert).await;
    assert!(
        status == StatusCode::FORBIDDEN || status == StatusCode::UNAUTHORIZED,
        "a lake machine's certificate is not the agent's: {status}"
    );

    // The machines a module of the master resolves (role_values'
    // `master_hosts`): a list, for the agent's certificate alone.
    let (status, body) = get_at(&app, "/updater/v1/machines", &agent).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["machines"].is_array(), "{body}");
    let (status, _) = get_at(&app, "/updater/v1/machines", &lake.cert).await;
    assert!(
        status == StatusCode::FORBIDDEN || status == StatusCode::UNAUTHORIZED,
        "not for a lake machine: {status}"
    );
    drop(db);
}
