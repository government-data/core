//! `/drafts/{key}`: a person's unsaved form drafts, kept across a session's
//! end. The owner only (another person gets none, 204), capped at 256 KiB, kept
//! 24 hours, gone at an explicit sign-out and with the account.

use std::sync::Arc;
use std::time::Duration;

use application::HealthService;
use auth_gateway::http::drafts::ForgetDraftsAtSignOut;
use auth_gateway::{AuditService, BootstrapService, LoginService, SessionService};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use infrastructure::{
    Argon2Hasher, Argon2Params, PgAdminRepository, PgAuditRepository, PgDraftStore, PgHealthCheck,
    PgIpLockoutStore, PgSessionRepository, SecureRandomTokens, SystemClock,
};
use tower::ServiceExt;

const ADMIN_EMAIL: &str = "admin@example.com";
const OTHER_EMAIL: &str = "other@example.com";
const PASSWORD: &str = "Str0ngEnoughPassphrase!";
const KEY: &str = "settings.mail:mail";

fn router(pool: sqlx::PgPool) -> axum::Router {
    let health = HealthService::new(Arc::new(PgHealthCheck::new(pool.clone())));
    let login = LoginService::new(
        Arc::new(PgAdminRepository::new(pool.clone())),
        Arc::new(PgIpLockoutStore::new(pool.clone())),
        Arc::new(Argon2Hasher::new(Argon2Params::owasp_default()).unwrap()),
        Arc::new(SystemClock),
        auth_gateway::LockoutPolicy::recommended(),
    );
    let drafts = Arc::new(PgDraftStore::new(pool.clone()));
    let sessions = SessionService::new(
        Arc::new(PgSessionRepository::new(pool.clone())),
        Arc::new(SecureRandomTokens),
        Arc::new(SystemClock),
        auth_gateway::SessionPolicy::recommended(),
    )
    .with_sign_out(Arc::new(ForgetDraftsAtSignOut(drafts.clone())));
    let audit = AuditService::new(Arc::new(PgAuditRepository::new(pool.clone())));
    api::router(
        health,
        login,
        sessions.clone(),
        audit,
        Arc::new(PgAdminRepository::new(pool.clone())),
        None,
        application::PlatformService::new(Arc::new(infrastructure::PgPlatformRepository::new(
            pool.clone(),
        ))),
        None,
        None,
        None,
        &[],
        api::rate_limit::RateLimitConfig {
            max_requests: 100,
            window: Duration::from_secs(60),
        },
    )
    .merge(api::drafts::routes(drafts, sessions))
}

/// The first admin, and a second person with the same password.
async fn seed(pool: &sqlx::PgPool) {
    let hasher = Arc::new(Argon2Hasher::new(Argon2Params::owasp_default()).unwrap());
    BootstrapService::new(
        Arc::new(PgAdminRepository::new(pool.clone())),
        hasher,
        auth_gateway::PasswordPolicy::recommended(),
    )
    .create_first_admin(ADMIN_EMAIL, PASSWORD)
    .await
    .unwrap();
    // One connection: the temporary table lives in its session.
    sqlx::raw_sql(
        "CREATE TEMP TABLE other AS SELECT * FROM admin_users; \
         UPDATE other SET id = gen_random_uuid(), email = 'other@example.com'; \
         INSERT INTO admin_users SELECT * FROM other; \
         DROP TABLE other;",
    )
    .execute(pool)
    .await
    .unwrap();
}

/// A browser's session: its cookie and CSRF token.
struct Browser {
    session: String,
    csrf: String,
}

fn cookie(response: &axum::http::Response<Body>, name: &str) -> String {
    response
        .headers()
        .get_all("set-cookie")
        .iter()
        .find_map(|v| {
            let (pair, _) = v.to_str().ok()?.split_once(';')?;
            let (k, v) = pair.split_once('=')?;
            (k == name).then(|| v.to_string())
        })
        .unwrap_or_else(|| panic!("no {name} cookie"))
}

async fn sign_in(app: &axum::Router, email: &str) -> Browser {
    let body = serde_json::json!({"email": email, "password": PASSWORD}).to_string();
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/auth/login")
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK, "login {email}");
    Browser {
        session: cookie(&response, "session"),
        csrf: cookie(&response, "csrf"),
    }
}

async fn call(app: &axum::Router, who: &Browser, method: &str, uri: &str, body: String) -> u16 {
    send(app, who, method, uri, body).await.0
}

async fn send(
    app: &axum::Router,
    who: &Browser,
    method: &str,
    uri: &str,
    body: String,
) -> (u16, serde_json::Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header(
                    "cookie",
                    format!("session={}; csrf={}", who.session, who.csrf),
                )
                .header("x-csrf-token", &who.csrf)
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

fn draft(values: serde_json::Value) -> String {
    serde_json::json!({ "values": values }).to_string()
}

async fn rows(pool: &sqlx::PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM drafts")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_draft_is_its_owners_only() {
    let db = testkit::spawn_test_db().await;
    seed(&db.pool).await;
    let app = router(db.pool.clone());
    let admin = sign_in(&app, ADMIN_EMAIL).await;
    let other = sign_in(&app, OTHER_EMAIL).await;
    let uri = format!("/drafts/{KEY}");

    let body = draft(serde_json::json!({"from_address": "x@example.com", "smtp_port": 587}));
    assert_eq!(call(&app, &admin, "PUT", &uri, body).await, 204);
    let (status, got) = send(&app, &admin, "GET", &uri, String::new()).await;
    assert_eq!(status, 200);
    assert_eq!(got["values"]["smtp_port"], 587);
    assert!(got["expires_at"].as_u64().unwrap() > got["updated_at"].as_u64().unwrap());

    // Another person sees none, and their delete leaves the owner's.
    assert_eq!(call(&app, &other, "GET", &uri, String::new()).await, 204);
    assert_eq!(call(&app, &other, "DELETE", &uri, String::new()).await, 204);
    assert_eq!(call(&app, &admin, "GET", &uri, String::new()).await, 200);

    // Saved again, replaced; deleted, gone.
    let body = draft(serde_json::json!({"smtp_port": 25}));
    assert_eq!(call(&app, &admin, "PUT", &uri, body).await, 204);
    let (_, got) = send(&app, &admin, "GET", &uri, String::new()).await;
    assert_eq!(got["values"], serde_json::json!({"smtp_port": 25}));
    assert_eq!(call(&app, &admin, "DELETE", &uri, String::new()).await, 204);
    let (status, got) = send(&app, &admin, "GET", &uri, String::new()).await;
    assert_eq!(
        (status, got),
        (204, serde_json::Value::Null),
        "none: no body"
    );
}

#[tokio::test]
async fn keys_bodies_and_sizes_are_checked() {
    let db = testkit::spawn_test_db().await;
    seed(&db.pool).await;
    let app = router(db.pool.clone());
    let admin = sign_in(&app, ADMIN_EMAIL).await;
    let uri = format!("/drafts/{KEY}");

    let big = "x".repeat(auth_gateway::DRAFT_MAX_BYTES);
    let body = draft(serde_json::json!({ "notes": big }));
    assert_eq!(call(&app, &admin, "PUT", &uri, body).await, 413);
    let fits = "x".repeat(auth_gateway::DRAFT_MAX_BYTES - 100);
    let body = draft(serde_json::json!({ "notes": fits }));
    assert_eq!(call(&app, &admin, "PUT", &uri, body).await, 204);

    let body = draft(serde_json::json!({}));
    assert_eq!(call(&app, &admin, "PUT", "/drafts/a%20b", body).await, 422);
    let long = format!("/drafts/{}", "a".repeat(201));
    assert_eq!(call(&app, &admin, "GET", &long, String::new()).await, 422);
    let not_object = serde_json::json!({"values": [1, 2]}).to_string();
    assert_eq!(call(&app, &admin, "PUT", &uri, not_object).await, 422);

    // Without a session, 401; a mutation without the CSRF header, 403.
    let response = app
        .clone()
        .oneshot(Request::get(&uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = app
        .clone()
        .oneshot(
            Request::delete(&uri)
                .header("cookie", format!("session={}", admin.session))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn an_expired_draft_is_not_answered_and_goes() {
    let db = testkit::spawn_test_db().await;
    seed(&db.pool).await;
    let app = router(db.pool.clone());
    let admin = sign_in(&app, ADMIN_EMAIL).await;
    let uri = format!("/drafts/{KEY}");
    let body = draft(serde_json::json!({"a": 1}));
    assert_eq!(call(&app, &admin, "PUT", &uri, body).await, 204);
    let ttl: f64 = sqlx::query_scalar(
        "SELECT extract(epoch FROM expires_at - updated_at)::float8 FROM drafts",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!((ttl - 86_400.0).abs() < 1.0, "{ttl}");

    sqlx::query("UPDATE drafts SET expires_at = now() - interval '1 second'")
        .execute(&db.pool)
        .await
        .unwrap();
    assert_eq!(call(&app, &admin, "GET", &uri, String::new()).await, 204);
    assert_eq!(rows(&db.pool).await, 0);
}

#[tokio::test]
async fn sign_out_and_account_deletion_take_the_drafts() {
    let db = testkit::spawn_test_db().await;
    seed(&db.pool).await;
    let app = router(db.pool.clone());
    let admin = sign_in(&app, ADMIN_EMAIL).await;
    let other = sign_in(&app, OTHER_EMAIL).await;
    for key in ["settings.mail:mail", "quality.map:map:asesores"] {
        let body = draft(serde_json::json!({"a": 1}));
        let uri = format!("/drafts/{key}");
        assert_eq!(call(&app, &admin, "PUT", &uri, body.clone()).await, 204);
        assert_eq!(call(&app, &other, "PUT", &uri, body).await, 204);
    }
    assert_eq!(rows(&db.pool).await, 4);

    // An explicit sign-out: the admin's drafts go, the other's stay.
    assert_eq!(
        call(&app, &admin, "POST", "/auth/logout", String::new()).await,
        204
    );
    assert_eq!(rows(&db.pool).await, 2);

    // A session that merely ends keeps them (until their 24 hours).
    sqlx::query("DELETE FROM admin_sessions")
        .execute(&db.pool)
        .await
        .unwrap();
    assert_eq!(rows(&db.pool).await, 2);

    // The account deleted: its drafts go with it.
    sqlx::query("DELETE FROM admin_users WHERE email = $1")
        .bind(OTHER_EMAIL)
        .execute(&db.pool)
        .await
        .unwrap();
    assert_eq!(rows(&db.pool).await, 0);
}
