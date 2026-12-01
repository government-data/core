//! A module's stores in the lake (quality-sdk decision 0019 point 4): the
//! update agent sends each store's keys and the main lake's adapter (the
//! testkit one, behind mTLS) makes the bucket and its user; sent again,
//! nothing changes; each made store is audited without its keys; a bad
//! name or another certificate is refused. Without `LAKE_ADMIN_URL`, the
//! main lake's adapter is found on its approved lake machine at each call.
//! Needs Docker.

use std::sync::Arc;

mod machine_certs;

use application::{Installed, MachinesService};
use auth_gateway::http::client_cert::ClientCertificates;
use auth_gateway::LakeRootKeyStore;
use auth_gateway::MachineRole;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use infrastructure::ca::{Ca, X509CertificateReader, DEFAULT_CA_VALIDITY};
use infrastructure::lake_admins::AdapterLakeAdmins;
use infrastructure::{PgAuditRepository, PgMachines, RingJoinTokenMint, SystemClock};
use machine_certs::{admin, csr, joined, key, origin, traefik_header};
use serde_json::{json, Value};
use testkit::lake::InMemoryLake;
use testkit::lake_admin::{serve, CALLER_ROLE};
use testkit::tls::TestCa;
use tower::ServiceExt;

/// The lakes' root keys, kept: the adapter keeps its own admin user.
struct RootKeys;

#[async_trait::async_trait]
impl LakeRootKeyStore for RootKeys {
    async fn keys(
        &self,
        _: &auth_gateway::Lake,
    ) -> Result<auth_gateway::LakeRootKeys, domain::RepositoryError> {
        Ok(auth_gateway::LakeRootKeys {
            access_key: "qdreplicaroot".into(),
            secret_key: "the-root-secret".into(),
        })
    }
}

async fn put(app: &axum::Router, path: &str, cert: &str, body: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("PUT")
        .uri(path)
        .header("x-forwarded-tls-client-cert", traefik_header(&[cert]))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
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

const PATH: &str = "/updater/v1/modules/observability/lake-stores";
const SECRET: &str = "a-store-secret-the-agent-issued-0123456789";

#[tokio::test]
async fn the_agent_s_store_keys_make_each_store_once_audited_without_keys() {
    let db = testkit::spawn_test_db().await;
    let pool = db.pool.clone();
    let tls = TestCa::new();
    let lake = serve(Arc::new(InMemoryLake::default()), &tls).await;
    let identity = tls.machine(CALLER_ROLE, "app-1").bundle();
    let admins = AdapterLakeAdmins::new(Some(&lake.url), &tls.pem, &identity, Arc::new(RootKeys));
    let made = Ca::create("test", DEFAULT_CA_VALIDITY).unwrap();
    let machines = MachinesService::new(
        Arc::new(PgMachines::new(pool.clone())),
        Arc::new(RingJoinTokenMint::new()),
        Arc::new(PgAuditRepository::new(pool.clone())),
        Arc::new(SystemClock),
    )
    .with_signer(Arc::new(Ca::load(&made.cert_pem, &made.key_pem).unwrap()))
    .with_lake_admin(Arc::new(admins));
    let certificates = ClientCertificates::trusting(Arc::new(X509CertificateReader));
    let app = api::updater_v1_lake_stores::routes(machines.clone(), certificates);
    let Installed::Signed { certificate, .. } = machines
        .install_updater("updater", &csr(&key()), None, &origin())
        .await
        .unwrap()
    else {
        panic!("signed");
    };
    let cert = certificate.pem;
    let body = json!({ "stores": {
        "logs": { "access_key": "obs-logs-user", "secret_key": SECRET },
        "metrics": { "access_key": "obs-metrics-user", "secret_key": SECRET } } })
    .to_string();

    let (status, answer) = put(&app, PATH, &cert, &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer["stores"],
        json!([
            { "name": "logs", "bucket": "qd-store-observability-logs", "state": "made" },
            { "name": "metrics", "bucket": "qd-store-observability-metrics", "state": "made" },
        ])
    );
    let state = lake.lake.snapshot();
    assert_eq!(
        state.stores.get("qd-store-observability-logs"),
        Some(&Some("obs-logs-user".to_string()))
    );
    assert_eq!(
        state.keys.get("obs-metrics-user").map(String::as_str),
        Some(SECRET)
    );

    let (status, answer) = put(&app, PATH, &cert, &body).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["stores"][0]["state"], "present");
    assert_eq!(lake.lake.snapshot().stores.len(), 2);

    let audited: Vec<(String, String)> = sqlx::query_as(
        "SELECT action, resource FROM admin_audit_events WHERE action LIKE 'lake:store%' ORDER BY resource",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        audited,
        [
            (
                "lake:store".into(),
                "lake/pool:main/store/qd-store-observability-logs".into()
            ),
            (
                "lake:store".into(),
                "lake/pool:main/store/qd-store-observability-metrics".into()
            ),
        ]
    );
    let leaked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM admin_audit_events e WHERE row_to_json(e)::text LIKE '%' || $1 || '%'",
    )
        .bind(SECRET)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(leaked, 0, "no key in the audit");

    for bad in [
        json!({ "stores": { "Logs": { "access_key": "a", "secret_key": SECRET } } }).to_string(),
        json!({ "stores": { "logs": { "access_key": "", "secret_key": SECRET } } }).to_string(),
        "not json".to_string(),
    ] {
        let (status, answer) = put(&app, PATH, &cert, &bad).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        assert!(!answer.to_string().contains(SECRET));
    }
    let other = tls.machine("app", "app-1").cert_pem;
    let (status, _) = put(&app, PATH, &other, &body).await;
    assert!(status == StatusCode::FORBIDDEN || status == StatusCode::UNAUTHORIZED);
    drop(db);
}

#[tokio::test]
async fn without_lake_admin_url_the_stores_go_to_the_approved_lake_machine() {
    let db = testkit::spawn_test_db().await;
    let pool = db.pool.clone();
    let tls = TestCa::new();
    let lake = serve(Arc::new(InMemoryLake::default()), &tls).await;
    let port: u16 = lake.url.rsplit(':').next().unwrap().parse().unwrap();
    let identity = tls.machine(CALLER_ROLE, "app-1").bundle();
    // The testkit adapter answers as `localhost`: a lake machine of that
    // name, its adapter at `<name>:<port>` instead of `admin.<name>:443`.
    let admins = AdapterLakeAdmins::new(None, &tls.pem, &identity, Arc::new(RootKeys))
        .replica_prefix("")
        .replica_port(port)
        .finding_main_lake_in(Arc::new(PgMachines::new(pool.clone())));
    let made = Ca::create("test", DEFAULT_CA_VALIDITY).unwrap();
    let machines = MachinesService::new(
        Arc::new(PgMachines::new(pool.clone())),
        Arc::new(RingJoinTokenMint::new()),
        Arc::new(PgAuditRepository::new(pool.clone())),
        Arc::new(SystemClock),
    )
    .with_signer(Arc::new(Ca::load(&made.cert_pem, &made.key_pem).unwrap()))
    .with_lake_admin(Arc::new(admins));
    let certificates = ClientCertificates::trusting(Arc::new(X509CertificateReader));
    let app = api::updater_v1_lake_stores::routes(machines.clone(), certificates);
    let Installed::Signed { certificate, .. } = machines
        .install_updater("updater", &csr(&key()), None, &origin())
        .await
        .unwrap()
    else {
        panic!("signed");
    };
    let cert = certificate.pem;
    let body = json!({ "stores": {
        "logs": { "access_key": "obs-logs-user", "secret_key": SECRET } } })
    .to_string();

    let (_, answer) = put(&app, PATH, &cert, &body).await;
    assert_ne!(
        answer["stores"][0]["state"], "made",
        "no lake machine yet: {answer}"
    );
    joined(&machines, MachineRole::Lake, "localhost").await;
    let (_, answer) = put(&app, PATH, &cert, &body).await;
    assert_ne!(
        answer["stores"][0]["state"], "made",
        "joined, not approved: {answer}"
    );
    assert!(lake.lake.snapshot().stores.is_empty());

    let all = machines.list().await.unwrap();
    let machine = all.iter().find(|m| m.name == "localhost").unwrap();
    machines
        .approve(&machine.id, &admin(), &origin())
        .await
        .unwrap();
    let (status, answer) = put(&app, PATH, &cert, &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["stores"][0]["state"], "made", "{answer}");
    assert_eq!(
        lake.lake
            .snapshot()
            .stores
            .get("qd-store-observability-logs"),
        Some(&Some("obs-logs-user".to_string()))
    );
    drop(db);
}
