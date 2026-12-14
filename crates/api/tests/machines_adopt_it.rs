//! A machine's certificate newer than the one the database recorded is
//! taken back as its own (user's ruling of 2026-12-14): a restore of a
//! database copied before the machine's last renewal brings back an older
//! serial, and the machine presents its renewed one. End to end: the real
//! use cases, PostgreSQL (its compare and set), a CA, the renew route with
//! the header as Traefik writes it. The restore is the machine's row set
//! back to an older certificate (one signed 8 hours before the one the
//! machine holds). Needs Docker.

use std::sync::Arc;

mod machine_certs;

use application::{Acceptance, MachinesService, RegistryCaller};
use auth_gateway::http::client_cert::ClientCertificates;
use auth_gateway::{MachineId, MachineRole};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use infrastructure::ca::{
    certificate_info, Ca, Lifetime, MachineIdentity, X509CertificateReader, DEFAULT_CA_VALIDITY,
};
use infrastructure::{PgAuditRepository, PgMachines, RingJoinTokenMint, SystemClock};
use machine_certs::{admin, csr, key, origin, presented, traefik_header, Held};
use serde_json::{json, Value};
use tower::ServiceExt;

const RENEW: &str = "/internal/machines/renew";
/// The serial the restored database recorded.
const RECORDED: &str = "0abc01";

struct World {
    app: axum::Router,
    machines: MachinesService,
    ca: Ca,
    pool: sqlx::PgPool,
    _db: testkit::TestDb,
}

async fn world() -> World {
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
    let certificates = ClientCertificates::trusting(Arc::new(X509CertificateReader));
    let app = api::machines::renew::routes(machines.clone(), certificates);
    World {
        app,
        machines,
        ca: Ca::load(&made.cert_pem, &made.key_pem).unwrap(),
        pool,
        _db: db,
    }
}

/// `name` joined and approved, holding its certificate.
async fn approved(w: &World, role: MachineRole, name: &str) -> Held {
    let held = machine_certs::joined(&w.machines, role, name).await;
    w.machines
        .approve(&id(w, name).await, &admin(), &origin())
        .await
        .unwrap();
    held
}

async fn id(w: &World, name: &str) -> MachineId {
    let id: String =
        sqlx::query_scalar("SELECT id::text FROM machines WHERE name = $1 AND state <> 'retired'")
            .bind(name)
            .fetch_one(&w.pool)
            .await
            .unwrap();
    MachineId::new(id)
}

/// The database restored from a copy older than `name`'s last renewal: it
/// records `RECORDED`, signed `hours_ago` (a day's term).
async fn restore(w: &World, name: &str, hours_ago: i64) {
    sqlx::query(
        "UPDATE machines SET cert_serial = $2, \
           cert_not_after = now() + make_interval(hours => 24 - $3::int), \
           cert_serial_next = NULL, cert_not_after_next = NULL \
         WHERE name = $1 AND state <> 'retired'",
    )
    .bind(name)
    .bind(RECORDED)
    .bind(hours_ago as i32)
    .execute(&w.pool)
    .await
    .unwrap();
}

async fn recorded(w: &World, name: &str) -> String {
    sqlx::query_scalar("SELECT cert_serial FROM machines WHERE name = $1 AND state <> 'retired'")
        .bind(name)
        .fetch_one(&w.pool)
        .await
        .unwrap()
}

async fn adoptions(w: &World) -> Vec<(String, String)> {
    let rows = sqlx::query_as(
        "SELECT action, resource FROM admin_audit_events \
         WHERE event_type = 'certificate_adopted' ORDER BY occurred_at, id",
    );
    rows.fetch_all(&w.pool).await.unwrap()
}

fn serial(held: &Held) -> String {
    certificate_info(&held.cert).unwrap().serial
}

async fn renew(w: &World, held: &Held) -> StatusCode {
    let request = Request::post(RENEW)
        .header("x-forwarded-for", "203.0.113.5")
        .header("content-type", "application/json")
        .header("x-forwarded-tls-client-cert", traefik_header(&[&held.cert]));
    let body = Body::from(json!({ "csr": csr(&key()) }).to_string());
    let response = w.app.clone().oneshot(request.body(body).unwrap()).await;
    let response = response.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await;
    let _: Value = serde_json::from_slice(&bytes.unwrap()).unwrap_or(Value::Null);
    status
}

#[tokio::test]
async fn after_a_restore_a_machine_s_newer_certificate_is_taken_back() {
    let w = world().await;
    let held = approved(&w, MachineRole::TrinoWorker, "worker-01").await;
    restore(&w, "worker-01", 8).await;

    let call = w
        .machines
        .registry_caller(&presented(&held.cert), &origin())
        .await
        .unwrap();
    assert!(matches!(call, RegistryCaller::Approved(_)), "{call:?}");
    assert_eq!(recorded(&w, "worker-01").await, serial(&held));
    assert_eq!(
        adoptions(&w).await,
        [(
            format!("adopt:{RECORDED}:{}", serial(&held)),
            "machine/worker-01".to_string()
        )]
    );
    // Now the one in use: it renews, and nothing more is taken back.
    assert_eq!(renew(&w, &held).await, StatusCode::OK);
    assert_eq!(adoptions(&w).await.len(), 1);
}

#[tokio::test]
async fn renewing_right_after_a_restore_is_not_refused() {
    let w = world().await;
    let held = approved(&w, MachineRole::Lake, "lake-01").await;
    restore(&w, "lake-01", 8).await;
    assert_eq!(renew(&w, &held).await, StatusCode::OK);
    assert_eq!(adoptions(&w).await.len(), 1);
    let refused: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM admin_audit_events WHERE event_type = 'certificate_refused'",
    )
    .fetch_one(&w.pool)
    .await
    .unwrap();
    assert_eq!(refused, 0);
}

#[tokio::test]
async fn an_older_certificate_than_the_recorded_one_is_refused() {
    let w = world().await;
    let held = approved(&w, MachineRole::TrinoWorker, "worker-01").await;
    // The database records one signed an hour from now: the held one is
    // older.
    restore(&w, "worker-01", -1).await;
    let refused = w.machines.accepts(&presented(&held.cert)).await.unwrap();
    assert_eq!(refused, Acceptance::Refused);
    // One signed with it, within the CA's five minutes: not newer either.
    restore(&w, "worker-01", 0).await;
    let refused = w.machines.accepts(&presented(&held.cert)).await.unwrap();
    assert_eq!(refused, Acceptance::Refused);
    assert_eq!(renew(&w, &held).await, StatusCode::UNAUTHORIZED);
    assert_eq!(recorded(&w, "worker-01").await, RECORDED);
    assert!(adoptions(&w).await.is_empty());
}

#[tokio::test]
async fn a_revoked_serial_or_one_before_the_machine_s_revocation_is_refused() {
    let w = world().await;
    let held = approved(&w, MachineRole::TrinoWorker, "worker-01").await;
    restore(&w, "worker-01", 8).await;
    sqlx::query(
        "INSERT INTO revoked_certificates (serial, machine_name, role, not_after, reason) \
         VALUES ($1, 'worker-01', 'trino-worker', now() + interval '1 day', 'restored')",
    )
    .bind(serial(&held))
    .execute(&w.pool)
    .await
    .unwrap();
    let refused = w.machines.accepts(&presented(&held.cert)).await.unwrap();
    assert_eq!(refused, Acceptance::Refused);
    sqlx::query("DELETE FROM revoked_certificates")
        .execute(&w.pool)
        .await
        .unwrap();

    // The machine signed again on the spot a minute from now: everything
    // of it that starts earlier is revoked.
    sqlx::query(
        "INSERT INTO revoked_before (role, machine_name, before, reason) \
         VALUES ('trino-worker', 'worker-01', now() + interval '1 minute', 'replaced')",
    )
    .execute(&w.pool)
    .await
    .unwrap();
    let refused = w.machines.accepts(&presented(&held.cert)).await.unwrap();
    assert_eq!(refused, Acceptance::Refused);
    assert_eq!(renew(&w, &held).await, StatusCode::UNAUTHORIZED);
    // Another machine's moment does not touch it.
    sqlx::query("UPDATE revoked_before SET machine_name = 'worker-02'")
        .execute(&w.pool)
        .await
        .unwrap();
    let accepted = w.machines.accepts(&presented(&held.cert)).await.unwrap();
    assert!(matches!(accepted, Acceptance::Accepted(_)));
}

#[tokio::test]
async fn another_machine_s_certificate_is_not_taken_back() {
    let w = world().await;
    approved(&w, MachineRole::TrinoWorker, "worker-01").await;
    let other = approved(&w, MachineRole::TrinoWorker, "worker-02").await;
    restore(&w, "worker-01", 8).await;
    // worker-02's certificate is worker-02's: worker-01 stays as recorded.
    let accepted = w.machines.accepts(&presented(&other.cert)).await.unwrap();
    assert!(matches!(accepted, Acceptance::Accepted(m) if m.name == "worker-02"));
    assert_eq!(recorded(&w, "worker-01").await, RECORDED);
    // Our CA's certificate naming worker-01 for another role: refused.
    let key = key();
    let identity = MachineIdentity::new("lake", "worker-01", ["worker-01"]).unwrap();
    let issued = w.ca.sign(&csr(&key), &identity, Lifetime::MACHINE).unwrap();
    let refused = w.machines.accepts(&presented(&issued.pem)).await.unwrap();
    assert_eq!(refused, Acceptance::Refused);
    assert_eq!(recorded(&w, "worker-01").await, RECORDED);
    // A retired machine takes nothing back.
    let held = approved(&w, MachineRole::TrinoWorker, "worker-03").await;
    restore(&w, "worker-03", 8).await;
    let worker_03 = id(&w, "worker-03").await;
    w.machines
        .retire(&worker_03, &admin(), &origin())
        .await
        .unwrap();
    let refused = w.machines.accepts(&presented(&held.cert)).await.unwrap();
    assert_eq!(refused, Acceptance::Refused);
    assert!(adoptions(&w).await.is_empty());
}

#[tokio::test]
async fn presented_at_once_it_is_taken_back_once() {
    let w = world().await;
    let held = approved(&w, MachineRole::TrinoWorker, "worker-01").await;
    restore(&w, "worker-01", 8).await;
    let calls: Vec<_> = (0..12)
        .map(|_| {
            let (machines, cert) = (w.machines.clone(), presented(&held.cert));
            tokio::spawn(async move { machines.accepts(&cert).await })
        })
        .collect();
    for call in calls {
        let answer = call.await.unwrap();
        assert!(matches!(answer, Ok(Acceptance::Accepted(_))), "{answer:?}");
    }
    assert_eq!(recorded(&w, "worker-01").await, serial(&held));
    assert_eq!(adoptions(&w).await.len(), 1);
}
