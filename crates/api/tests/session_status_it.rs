//! `GET /auth/session`: whether the browser's session is alive and when it
//! ends, read WITHOUT sliding its idle window (the shell asks it when the
//! person comes back to the tab).

use std::sync::Arc;
use std::time::Duration;

use application::HealthService;
use auth_gateway::{AuditService, SessionService};
use auth_gateway::{BootstrapService, LoginService};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use infrastructure::{
    Argon2Hasher, Argon2Params, PgAdminRepository, PgAuditRepository, PgHealthCheck,
    PgIpLockoutStore, PgSessionRepository, SecureRandomTokens, SystemClock,
};
use tower::ServiceExt;

const ADMIN_EMAIL: &str = "admin@example.com";
const ADMIN_PASSWORD: &str = "Str0ngEnoughPassphrase!";

async fn router(pool: sqlx::PgPool) -> axum::Router {
    let health = HealthService::new(Arc::new(PgHealthCheck::new(pool.clone())));
    let login = LoginService::new(
        Arc::new(PgAdminRepository::new(pool.clone())),
        Arc::new(PgIpLockoutStore::new(pool.clone())),
        Arc::new(Argon2Hasher::new(Argon2Params::owasp_default()).unwrap()),
        Arc::new(SystemClock),
        auth_gateway::LockoutPolicy::recommended(),
    );
    let sessions = SessionService::new(
        Arc::new(PgSessionRepository::new(pool.clone())),
        Arc::new(SecureRandomTokens),
        Arc::new(SystemClock),
        auth_gateway::SessionPolicy::recommended(),
    );
    let audit = AuditService::new(Arc::new(PgAuditRepository::new(pool.clone())));
    api::router(
        health,
        login,
        sessions,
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
}

async fn seed_admin(pool: sqlx::PgPool) {
    let hasher = Arc::new(Argon2Hasher::new(Argon2Params::owasp_default()).unwrap());
    BootstrapService::new(
        Arc::new(PgAdminRepository::new(pool)),
        hasher,
        auth_gateway::PasswordPolicy::recommended(),
    )
    .create_first_admin(ADMIN_EMAIL, ADMIN_PASSWORD)
    .await
    .unwrap();
}

fn login_body(email: &str, password: &str) -> Body {
    Body::from(serde_json::json!({"email": email, "password": password}).to_string())
}

fn cookie_value(response: &axum::http::Response<Body>, name: &str) -> String {
    response
        .headers()
        .get_all("set-cookie")
        .iter()
        .find_map(|v| {
            let s = v.to_str().ok()?;
            let (pair, _rest) = s.split_once(';')?;
            let (k, v) = pair.split_once('=')?;
            (k == name).then(|| v.to_string())
        })
        .unwrap_or_else(|| panic!("no {name} cookie in response"))
}

async fn login_and_get_session_cookie(app: &axum::Router, email: &str, password: &str) -> String {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/auth/login")
                .header("content-type", "application/json")
                .body(login_body(email, password))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK, "login must succeed");
    cookie_value(&response, "session")
}

async fn get(app: &axum::Router, uri: &str, session: Option<&str>) -> axum::http::Response<Body> {
    let mut request = Request::builder().method("GET").uri(uri);
    if let Some(s) = session {
        request = request.header("cookie", format!("session={s}"));
    }
    app.clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

async fn last_seen(pool: &sqlx::PgPool) -> f64 {
    sqlx::query_scalar("SELECT extract(epoch FROM last_seen_at)::float8 FROM admin_sessions")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn session_status_answers_without_using_the_session() {
    let db = testkit::spawn_test_db().await;
    seed_admin(db.pool.clone()).await;
    let app = router(db.pool.clone()).await;
    let session = login_and_get_session_cookie(&app, ADMIN_EMAIL, ADMIN_PASSWORD).await;
    let seen = last_seen(&db.pool).await;

    tokio::time::sleep(Duration::from_millis(1100)).await;
    let response = get(&app, "/auth/session", Some(&session)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["active"], true);
    let idle = body["idle_timeout_secs"].as_u64().unwrap();
    assert_eq!(idle, 8 * 3600);
    let idle_at = body["idle_expires_at"].as_u64().unwrap();
    let absolute_at = body["absolute_expires_at"].as_u64().unwrap();
    assert!(idle_at <= absolute_at);
    assert_eq!(idle_at, (seen as u64) + idle);
    let idle_left = body["idle_left_secs"].as_u64().unwrap();
    assert!(idle_left < idle && idle_left > idle - 60, "{idle_left}");
    assert!(body["absolute_left_secs"].as_u64().unwrap() > idle_left);
    // Asking did not slide the idle window.
    assert_eq!(last_seen(&db.pool).await, seen);

    // A real request does.
    assert_eq!(
        get(&app, "/auth/me", Some(&session)).await.status(),
        StatusCode::OK
    );
    assert!(last_seen(&db.pool).await > seen);
}

#[tokio::test]
async fn session_status_without_a_live_session_is_401() {
    let db = testkit::spawn_test_db().await;
    seed_admin(db.pool.clone()).await;
    let app = router(db.pool.clone()).await;
    assert_eq!(
        get(&app, "/auth/session", None).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        get(&app, "/auth/session", Some("not-a-session"))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let session = login_and_get_session_cookie(&app, ADMIN_EMAIL, ADMIN_PASSWORD).await;
    sqlx::query("UPDATE admin_sessions SET last_seen_at = now() - interval '9 hours'")
        .execute(&db.pool)
        .await
        .unwrap();
    assert_eq!(
        get(&app, "/auth/session", Some(&session)).await.status(),
        StatusCode::UNAUTHORIZED
    );
    // The expired row is gone.
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM admin_sessions")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}
