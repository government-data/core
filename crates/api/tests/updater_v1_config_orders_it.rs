//! Settings → Entity configuration's orders (decision 0114) as the update
//! agent takes them: queued in memory, handed once with its certificate
//! (the passwords with it, then gone), the outcome kept for the page; a
//! machine's certificate refused. Needs Docker.

use std::sync::Arc;

mod machine_certs;

use application::{
    Installed, MachinesService, NewConfigOrder, SeedOptions, SeedPasswords, UpdatesService,
};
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

#[tokio::test]
async fn the_agent_takes_an_order_once_and_tells_its_outcome() {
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
    let app = api::updater_v1::routes(updates.clone(), machines.clone(), certificates);
    let Installed::Signed { certificate, .. } = machines
        .install_updater("updater", &csr(&key()), None, &origin())
        .await
        .unwrap()
    else {
        panic!("signed");
    };
    let agent = certificate.pem;
    let lake = joined(&machines, MachineRole::Lake, "lake-1").await;
    for m in machines.list().await.unwrap() {
        if m.state == MachineState::Pending {
            machines.approve(&m.id, &admin(), &origin()).await.unwrap();
        }
    }

    let (status, body) = call(&app, "GET", "/updater/v1/version", &agent, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["features"]
        .as_array()
        .unwrap()
        .contains(&json!("config-orders")));
    let next = "/updater/v1/config-orders/next";
    let (status, body) = call(&app, "GET", next, &agent, None).await;
    assert_eq!((status, &body["order"]), (StatusCode::OK, &Value::Null));

    let order = NewConfigOrder::Seed {
        options: SeedOptions {
            server: "10.80.0.1".into(),
            port: Some(1433),
            source: Some("sqlserver".into()),
            ..SeedOptions::default()
        },
        passwords: SeedPasswords {
            sql_password: "s3cret".into(),
            reader_password: "r3ader".into(),
        },
    };
    let v = updates
        .queue_config_order(order, "account-1", chrono::Utc::now())
        .unwrap();
    let (status, _) = call(&app, "GET", next, &lake.cert, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a machine's certificate");
    let (status, body) = call(&app, "GET", next, &agent, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["order"]["id"], v.id.as_str());
    assert_eq!(body["order"]["seed"]["source"], "sqlserver");
    assert_eq!(body["order"]["passwords"]["sql_password"], "s3cret");
    let (_, again) = call(&app, "GET", next, &agent, None).await;
    assert_eq!(again["order"], Value::Null, "handed once");

    let done = format!("/updater/v1/config-orders/{}", v.id);
    let outcome = json!({ "ok": true, "lines": ["step 0001-base", "sown"] });
    let (status, _) = call(&app, "PUT", &done, &agent, Some(outcome.clone())).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = call(&app, "PUT", &done, &agent, Some(outcome)).await;
    assert_eq!(status, StatusCode::CONFLICT, "told once");
    let (status, _) = call(
        &app,
        "PUT",
        "/updater/v1/config-orders/nope",
        &agent,
        Some(json!({ "ok": false })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let listed = updates.config_orders(chrono::Utc::now());
    assert_eq!(listed[0].state.name(), "done");
    assert_eq!(listed[0].lines.len(), 2);
    assert!(!format!("{listed:?}").contains("s3cret"));
}
