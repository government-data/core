//! An expired machine recovers its certificate (decision 0099), end to end:
//! the real routes and use cases, PostgreSQL, a CA and keys made in each
//! test, and a clock the test moves forward so that a day's certificate has
//! expired for the API. Needs Docker.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

mod machine_certs;

use application::{recovery_message, Acceptance, MachinesService};
use auth_gateway::{CertificateSigner, MachineId, MachineRole};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use base64::Engine as _;
use infrastructure::ca::{certificate_info, Ca, Lifetime, MachineIdentity, DEFAULT_CA_VALIDITY};
use infrastructure::{PgAuditRepository, PgMachines, RingJoinTokenMint};
use machine_certs::{admin, csr, joined, key, origin, Held};
use rcgen::KeyPair;
use ring::rand::SystemRandom;
use ring::signature::{EcdsaKeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};
use serde_json::{json, Value};
use tower::ServiceExt;

const DAY: Duration = Duration::from_secs(24 * 3600);

/// The system's time, moved forward by the test.
#[derive(Default)]
struct Moved(Mutex<Duration>);

impl domain::Clock for Moved {
    fn now(&self) -> SystemTime {
        SystemTime::now() + *self.0.lock().unwrap()
    }
}

struct World {
    app: axum::Router,
    machines: MachinesService,
    clock: Arc<Moved>,
    ca: Ca,
    pool: sqlx::PgPool,
    _db: testkit::TestDb,
}

async fn world(max_requests: u32) -> World {
    let db = testkit::spawn_test_db().await;
    let pool = db.pool.clone();
    let clock = Arc::new(Moved::default());
    let made = Ca::create("test", DEFAULT_CA_VALIDITY).unwrap();
    let machines = MachinesService::new(
        Arc::new(PgMachines::new(pool.clone())),
        Arc::new(RingJoinTokenMint::new()),
        Arc::new(PgAuditRepository::new(pool.clone())),
        clock.clone(),
    )
    .with_signer(Arc::new(Ca::load(&made.cert_pem, &made.key_pem).unwrap()));
    let limit = api::rate_limit::RateLimitConfig {
        max_requests,
        window: Duration::from_secs(60),
    };
    World {
        app: api::machines::recover::routes(machines.clone(), limit),
        machines,
        clock,
        ca: Ca::load(&made.cert_pem, &made.key_pem).unwrap(),
        pool,
        _db: db,
    }
}

impl World {
    fn advance(&self, by: Duration) {
        *self.clock.0.lock().unwrap() += by;
    }

    async fn id(&self, name: &str) -> MachineId {
        let id: String = sqlx::query_scalar(
            "SELECT id::text FROM machines WHERE name = $1 AND state <> 'retired'",
        )
        .bind(name)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        MachineId::new(id)
    }

    /// `name` joined as `role` and approved.
    async fn approved(&self, role: MachineRole, name: &str) -> Held {
        let held = joined(&self.machines, role, name).await;
        let id = self.id(name).await;
        self.machines
            .approve(&id, &admin(), &origin())
            .await
            .unwrap();
        held
    }

    async fn call(&self, request: Request<Body>) -> (StatusCode, Value) {
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await;
        let body = serde_json::from_slice(&bytes.unwrap()).unwrap_or(Value::Null);
        (status, body)
    }

    async fn nonce(&self) -> String {
        let request = Request::get("/install/recover/nonce")
            .header("x-forwarded-for", "203.0.113.5")
            .body(Body::empty());
        let (status, body) = self.call(request.unwrap()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["expires_in"], 60);
        body["nonce"].as_str().unwrap().to_string()
    }

    /// `held` recovers with a new key and a fresh nonce, the proof signed
    /// with `signer` (its own key unless another is given).
    async fn recover(&self, held: &Held, signer: Option<&KeyPair>) -> Attempt {
        let nonce = self.nonce().await;
        self.recover_with(held, signer, &nonce).await
    }

    async fn recover_with(&self, held: &Held, signer: Option<&KeyPair>, nonce: &str) -> Attempt {
        let new = key();
        let request = csr(&new);
        let name = certificate_info(&held.cert).unwrap().common_name.unwrap();
        let message = recovery_message(nonce, &request, &name);
        let proof = sign(signer.unwrap_or(&held.key), &message);
        let body = json!({
            "certificate": held.cert, "csr": request, "nonce": nonce, "proof": proof,
        });
        let request = Request::post("/install/recover")
            .header("x-forwarded-for", "203.0.113.5")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()));
        let (status, body) = self.call(request.unwrap()).await;
        let cert = body["certificate"].as_str().map(str::to_string);
        Attempt {
            status,
            body,
            held: cert.map(|cert| Held { key: new, cert }),
        }
    }

    /// The recovery's audit actions, in order.
    async fn audited(&self) -> Vec<(String, String)> {
        let rows = sqlx::query_as(
            "SELECT event_type, action FROM admin_audit_events \
             WHERE action LIKE 'recover:%' ORDER BY occurred_at, id",
        );
        rows.fetch_all(&self.pool).await.unwrap()
    }

    async fn count(&self, action: &(String, String)) -> usize {
        self.audited().await.iter().filter(|a| *a == action).count()
    }

    /// `attempt` is refused with the generic answer, and audited once with
    /// `reason` (the audit's times are whole seconds: counted, not ordered).
    async fn refused_for(&self, attempt: impl std::future::Future<Output = Attempt>, reason: &str) {
        let expected = (
            "certificate_refused".to_string(),
            format!("recover:{reason}"),
        );
        let before = self.count(&expected).await;
        let attempt = attempt.await;
        assert_eq!(
            (attempt.status, attempt.body["code"].as_str()),
            (StatusCode::UNAUTHORIZED, Some("recover_refused")),
            "{reason}"
        );
        assert_eq!(self.count(&expected).await, before + 1, "{reason}");
    }
}

struct Attempt {
    status: StatusCode,
    body: Value,
    held: Option<Held>,
}

/// ECDSA P-256 SHA-256, ASN.1 DER, base64: as the node agent signs.
fn sign(key: &KeyPair, message: &[u8]) -> String {
    let rng = SystemRandom::new();
    let alg = &ECDSA_P256_SHA256_ASN1_SIGNING;
    let pair = EcdsaKeyPair::from_pkcs8(alg, &key.serialize_der(), &rng).unwrap();
    let signature = pair.sign(&rng, message).unwrap();
    base64::engine::general_purpose::STANDARD.encode(signature.as_ref())
}

fn serial(held: &Held) -> String {
    certificate_info(&held.cert).unwrap().serial
}

#[tokio::test]
async fn an_expired_machine_recovers_and_its_new_certificate_replaces_the_old() {
    let w = world(100).await;
    let old = w.approved(MachineRole::Lake, "lake-01").await;
    w.advance(DAY + Duration::from_secs(3600));
    let attempt = w.recover(&old, None).await;
    assert_eq!(attempt.status, StatusCode::OK, "{}", attempt.body);
    let new = attempt.held.unwrap();
    let info = certificate_info(&new.cert).unwrap();
    assert_eq!(
        (info.unit.as_deref(), info.common_name.as_deref()),
        (Some("lake"), Some("lake-01"))
    );
    assert_eq!(attempt.body["serial"], info.serial.as_str());
    assert_eq!(attempt.body["state"], "approved");
    let lasts = info.not_after - info.not_before;
    assert!(lasts <= chrono::Duration::hours(24) + chrono::Duration::minutes(5));
    // It is the new key's.
    let proof = sign(&new.key, b"mine");
    let proof = base64::engine::general_purpose::STANDARD
        .decode(proof)
        .unwrap();
    assert!(w.ca.proves(&new.cert, b"mine", &proof));

    // A lost answer: the old one may recover again until the new one is used.
    let again = w.recover(&old, None).await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.body);
    let newer = again.held.unwrap();
    let used = w.machines.accepts("lake-01", &serial(&newer)).await;
    assert!(matches!(used, Ok(Acceptance::Accepted(_))));
    // Used: the old one is superseded.
    w.refused_for(w.recover(&old, None), "serial").await;
    let accepted = ("certificate_issued".to_string(), "recover:lake".to_string());
    assert_eq!(w.count(&accepted).await, 2);
}

#[tokio::test]
async fn a_certificate_not_yet_expired_or_past_the_grace_does_not_recover() {
    let w = world(100).await;
    let held = w.approved(MachineRole::TrinoWorker, "worker-01").await;
    w.refused_for(w.recover(&held, None), "not-expired").await;
    w.advance(DAY + Duration::from_secs(30 * 24 * 3600) + Duration::from_secs(600));
    w.refused_for(w.recover(&held, None), "grace").await;
}

#[tokio::test]
async fn a_bad_proof_a_reused_nonce_and_another_ca_are_refused() {
    let w = world(100).await;
    let held = w.approved(MachineRole::TrinoWorker, "worker-01").await;
    w.advance(DAY * 2);
    // Signed with another key.
    w.refused_for(w.recover(&held, Some(&key())), "proof").await;
    // A nonce used once is gone, whatever came of it.
    let nonce = w.nonce().await;
    let first = w.recover_with(&held, Some(&key()), &nonce).await;
    assert_eq!(first.status, StatusCode::UNAUTHORIZED);
    w.refused_for(w.recover_with(&held, None, &nonce), "nonce")
        .await;
    w.refused_for(w.recover_with(&held, None, "invented"), "nonce")
        .await;
    // The same subject from another CA.
    let other = Ca::create("test", DEFAULT_CA_VALIDITY).unwrap();
    let other = Ca::load(&other.cert_pem, &other.key_pem).unwrap();
    let k = key();
    let foreign = other.sign(
        &csr(&k),
        &identity("trino-worker", "worker-01"),
        Lifetime::MACHINE,
    );
    let foreign = Held {
        key: k,
        cert: foreign.unwrap().pem,
    };
    w.refused_for(w.recover(&foreign, None), "certificate")
        .await;
    // And still it recovers with its own.
    assert_eq!(w.recover(&held, None).await.status, StatusCode::OK);
}

fn identity(role: &str, name: &str) -> MachineIdentity {
    MachineIdentity::new(role, name, [name]).unwrap()
}

#[tokio::test]
async fn pending_retired_and_another_role_never_recover() {
    let w = world(100).await;
    let pending = joined(&w.machines, MachineRole::TrinoWorker, "worker-01").await;
    let retired = w.approved(MachineRole::TrinoWorker, "worker-02").await;
    let id = w.id("worker-02").await;
    w.machines.retire(&id, &admin(), &origin()).await.unwrap();
    // The CA's own certificate for lake-01's name and serial, of another role.
    w.approved(MachineRole::Lake, "lake-01").await;
    let k = key();
    let role = w.ca.sign(
        &csr(&k),
        &identity("trino-worker", "lake-01"),
        Lifetime::MACHINE,
    );
    let role = role.unwrap();
    let lake_id = w.id("lake-01").await;
    let end = SystemTime::now() + DAY;
    let o = origin();
    let recorded = w
        .machines
        .record_certificate(&lake_id, &role.serial, end, &o);
    recorded.await.unwrap();
    let another_role = Held {
        key: k,
        cert: role.pem,
    };
    w.advance(DAY * 2);
    w.refused_for(w.recover(&pending, None), "state").await;
    w.refused_for(w.recover(&retired, None), "serial").await;
    w.refused_for(w.recover(&another_role, None), "subject")
        .await;
}

#[tokio::test]
async fn recovery_is_limited_per_address_and_per_machine() {
    let w = world(2).await;
    let held = w.approved(MachineRole::TrinoWorker, "worker-01").await;
    w.advance(DAY * 2);
    let nonce = w.nonce().await;
    let first = w.recover_with(&held, None, &nonce).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    let second = w.recover_with(&held, None, "invented").await;
    assert_eq!(second.status, StatusCode::UNAUTHORIZED);
    let third = w.recover_with(&held, None, "invented").await;
    assert_eq!(third.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(third.body["code"].is_string());
}
