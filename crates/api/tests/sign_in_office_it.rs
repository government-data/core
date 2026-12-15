//! Signing in from an office behind one NAT (load-test finding #9 of
//! 2026-12-09): many people share one client address, so the per-address
//! limit is sized for an office, the per-account limit and the lockout still
//! stop guessing one person's password, and redeeming an activation (or
//! password-reset) link is limited apart from signing in, per link.
//!
//! Drives the real routes against a real, freshly migrated Postgres via
//! `testkit`; argon2 runs with a small cost so fifty sign-ins stay quick.

use std::sync::Arc;
use std::time::Duration;

use api::rate_limit::{RateLimitConfig, SignInLimits};
use application::{HealthService, MailSlot, Mailer, OutgoingMail};
use async_trait::async_trait;
use auth_gateway::{AdminRepository, NewAdmin, PasswordHasher, PasswordPolicy};
use auth_gateway::{AuditService, LockoutPolicy, SessionService};
use auth_gateway::{LoginService, PasswordResetService};
use axum::body::Body;
use axum::http::{Request, Response, StatusCode};
use domain::{Email, Role};
use infrastructure::{
    Argon2Hasher, Argon2Params, PgAdminRepository, PgAuditRepository, PgHealthCheck,
    PgIpLockoutStore, PgPasswordResetStore, PgSessionRepository, ResetTokenAdapter,
    SecureRandomTokens, SystemClock,
};
use tower::ServiceExt;

const OFFICE: &str = "198.51.100.7";
const PASSWORD: &str = "Office-Passw0rd-123";
const BASE: &str = "https://orq.example.com";

/// Mail is configured (activation needs it); nothing is read back.
struct NoMail;

#[async_trait]
impl Mailer for NoMail {
    async fn send(&self, _mail: &OutgoingMail) -> Result<(), String> {
        Ok(())
    }
}

fn hasher() -> Arc<Argon2Hasher> {
    Arc::new(
        Argon2Hasher::new(Argon2Params {
            memory_kib: 1024,
            iterations: 1,
            parallelism: 1,
        })
        .unwrap(),
    )
}

struct World {
    app: axum::Router,
    admins: Arc<PgAdminRepository>,
    reset: PasswordResetService,
}

/// The routes as `serve` mounts them, with the account lockout `account`
/// and the per-address lockout of the server's defaults (50 failures).
fn world(pool: &sqlx::PgPool, limits: SignInLimits, account: LockoutPolicy) -> World {
    let admins = Arc::new(PgAdminRepository::new(pool.clone()));
    let login = LoginService::new(
        admins.clone(),
        Arc::new(PgIpLockoutStore::new(pool.clone())),
        hasher(),
        Arc::new(SystemClock),
        account,
    )
    .with_ip_policy(LockoutPolicy {
        max_attempts: 50,
        ..LockoutPolicy::recommended()
    });
    let sessions = SessionService::new(
        Arc::new(PgSessionRepository::new(pool.clone())),
        Arc::new(SecureRandomTokens),
        Arc::new(SystemClock),
        auth_gateway::SessionPolicy::recommended(),
    );
    let reset = PasswordResetService::new(
        admins.clone(),
        Arc::new(PgPasswordResetStore::new(pool.clone())),
        Arc::new(ResetTokenAdapter),
        hasher(),
        Arc::new(SystemClock),
        MailSlot::fixed(Arc::new(NoMail)),
        PasswordPolicy::recommended(),
        Duration::from_secs(30 * 60),
    );
    let app = api::router(
        HealthService::new(Arc::new(PgHealthCheck::new(pool.clone()))),
        login,
        sessions,
        AuditService::new(Arc::new(PgAuditRepository::new(pool.clone()))),
        admins.clone(),
        None,
        application::PlatformService::new(Arc::new(infrastructure::PgPlatformRepository::new(
            pool.clone(),
        ))),
        None,
        Some((
            reset.clone(),
            api::password_reset::ResetLinkBase::Fixed(BASE.into()),
        )),
        None,
        &[],
        limits,
    );
    World { app, admins, reset }
}

/// `n` active accounts `person-<i>@office.example` with [`PASSWORD`].
async fn people(admins: &PgAdminRepository, n: usize) -> Vec<String> {
    let hash = hasher().hash(PASSWORD).await.unwrap();
    let mut emails = Vec::new();
    for i in 0..n {
        let email = format!("person-{i}@office.example");
        admins
            .insert(&NewAdmin {
                email: Email::parse(&email).unwrap(),
                password_hash: hash.clone(),
                role: Role::parse("user").unwrap(),
            })
            .await
            .unwrap();
        emails.push(email);
    }
    emails
}

/// A pending account and the token of its activation link.
async fn invited(w: &World, email: &str) -> String {
    let id = w
        .admins
        .create_invited(
            &Email::parse(email).unwrap(),
            None,
            &Role::parse("user").unwrap(),
        )
        .await
        .unwrap();
    let link = w.reset.activation_link(&id, BASE, None).await.unwrap();
    link.split_once('#').unwrap().1.to_string()
}

async fn post(app: &axum::Router, ip: &str, uri: &str, body: serde_json::Value) -> Response<Body> {
    app.clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header("content-type", "application/json")
                .header("x-forwarded-for", ip)
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn sign_in(app: &axum::Router, ip: &str, email: &str, password: &str) -> Response<Body> {
    post(
        app,
        ip,
        "/auth/login",
        serde_json::json!({ "email": email, "password": password }),
    )
    .await
}

fn retry_after(response: &Response<Body>) -> u64 {
    response
        .headers()
        .get("retry-after")
        .expect("a 429 carries Retry-After")
        .to_str()
        .unwrap()
        .parse()
        .unwrap()
}

#[tokio::test]
async fn fifty_people_sign_in_from_one_office_address() {
    let db = testkit::spawn_test_db().await;
    let w = world(
        &db.pool,
        SignInLimits::recommended(),
        LockoutPolicy::recommended(),
    );

    for email in people(&w.admins, 50).await {
        let response = sign_in(&w.app, OFFICE, &email, PASSWORD).await;
        assert_eq!(response.status(), StatusCode::OK, "{email}");
    }
}

#[tokio::test]
async fn eleven_wrong_passwords_for_one_account_are_limited() {
    let db = testkit::spawn_test_db().await;
    // The lockout out of the way: this is the per-account rate limit, which
    // holds whatever address the attempts come from.
    let w = world(
        &db.pool,
        SignInLimits::recommended(),
        LockoutPolicy {
            max_attempts: 100,
            ..LockoutPolicy::recommended()
        },
    );
    let email = &people(&w.admins, 1).await[0];

    for i in 0..10 {
        let ip = format!("203.0.113.{i}");
        let response = sign_in(&w.app, &ip, email, "Wrong-Passw0rd-1").await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "attempt {i}");
    }
    let eleventh = sign_in(&w.app, "203.0.113.200", email, PASSWORD).await;
    assert_eq!(eleventh.status(), StatusCode::TOO_MANY_REQUESTS);
    let wait = retry_after(&eleventh);
    assert!(wait > 0 && wait <= 60, "Retry-After {wait}");

    // Another person of the same office is not touched.
    let other = sign_in(&w.app, "203.0.113.0", "nobody@office.example", "x").await;
    assert_eq!(other.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_lock_after_repeated_failures_stays() {
    let db = testkit::spawn_test_db().await;
    let w = world(
        &db.pool,
        SignInLimits::recommended(),
        LockoutPolicy::recommended(),
    );
    let email = &people(&w.admins, 1).await[0];

    for i in 0..5 {
        let response = sign_in(&w.app, OFFICE, email, "Wrong-Passw0rd-1").await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "attempt {i}");
    }
    // Locked: even the right password waits.
    let locked = sign_in(&w.app, OFFICE, email, PASSWORD).await;
    assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(retry_after(&locked) > 0);

    // The office's address is not locked by one person's failures.
    let others = people_named(&w.admins, "colleague@office.example").await;
    let response = sign_in(&w.app, OFFICE, &others, PASSWORD).await;
    assert_eq!(response.status(), StatusCode::OK);
}

async fn people_named(admins: &PgAdminRepository, email: &str) -> String {
    admins
        .insert(&NewAdmin {
            email: Email::parse(email).unwrap(),
            password_hash: hasher().hash(PASSWORD).await.unwrap(),
            role: Role::parse("user").unwrap(),
        })
        .await
        .unwrap();
    email.to_string()
}

#[tokio::test]
async fn activation_is_not_counted_with_sign_ins() {
    let db = testkit::spawn_test_db().await;
    let window = Duration::from_secs(60);
    let w = world(
        &db.pool,
        SignInLimits {
            per_ip: RateLimitConfig {
                max_requests: 5,
                window,
            },
            ..SignInLimits::recommended()
        },
        LockoutPolicy::recommended(),
    );

    // The office's address spends its sign-in budget.
    for i in 0..5 {
        let response = sign_in(&w.app, OFFICE, &format!("n{i}@office.example"), "x").await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    let refused = sign_in(&w.app, OFFICE, "n9@office.example", "x").await;
    assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS);

    // Activating from that same address is not refused by it.
    let token = invited(&w, "new@office.example").await;
    let check = post(
        &w.app,
        OFFICE,
        "/auth/password-reset/check",
        serde_json::json!({ "token": token }),
    )
    .await;
    assert_eq!(check.status(), StatusCode::OK);
    let confirm = post(
        &w.app,
        OFFICE,
        "/auth/password-reset/confirm",
        serde_json::json!({ "token": token, "password": PASSWORD }),
    )
    .await;
    assert_eq!(confirm.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn thirty_people_activate_from_one_office_address() {
    let db = testkit::spawn_test_db().await;
    let w = world(
        &db.pool,
        SignInLimits::recommended(),
        LockoutPolicy::recommended(),
    );

    for i in 0..30 {
        let email = format!("advisor-{i}@office.example");
        let token = invited(&w, &email).await;
        let check = post(
            &w.app,
            OFFICE,
            "/auth/password-reset/check",
            serde_json::json!({ "token": token }),
        )
        .await;
        assert_eq!(check.status(), StatusCode::OK, "{email}");
        let confirm = post(
            &w.app,
            OFFICE,
            "/auth/password-reset/confirm",
            serde_json::json!({ "token": token, "password": PASSWORD }),
        )
        .await;
        assert_eq!(confirm.status(), StatusCode::NO_CONTENT, "{email}");
        // And signs in at once, from the same address.
        let response = sign_in(&w.app, OFFICE, &email, PASSWORD).await;
        assert_eq!(response.status(), StatusCode::OK, "{email}");
    }
}

#[tokio::test]
async fn one_link_is_limited_by_its_token() {
    let db = testkit::spawn_test_db().await;
    let w = world(
        &db.pool,
        SignInLimits::recommended(),
        LockoutPolicy::recommended(),
    );
    let token = invited(&w, "guess@office.example").await;

    // Ten uses of one link (from anywhere) pass; the eleventh waits.
    for i in 0..10 {
        let ip = format!("203.0.113.{i}");
        let response = post(
            &w.app,
            &ip,
            "/auth/password-reset/confirm",
            serde_json::json!({ "token": token, "password": "weak" }),
        )
        .await;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }
    let eleventh = post(
        &w.app,
        "203.0.113.99",
        "/auth/password-reset/confirm",
        serde_json::json!({ "token": token, "password": PASSWORD }),
    )
    .await;
    assert_eq!(eleventh.status(), StatusCode::TOO_MANY_REQUESTS);
    let wait = retry_after(&eleventh);
    assert!(wait > 0 && wait <= 60, "Retry-After {wait}");

    // Another link, from the same address, is not.
    let other = invited(&w, "other@office.example").await;
    let check = post(
        &w.app,
        "203.0.113.99",
        "/auth/password-reset/check",
        serde_json::json!({ "token": other }),
    )
    .await;
    assert_eq!(check.status(), StatusCode::OK);
}
