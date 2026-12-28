//! Service accounts at a module's gate (quality decision 0114, point 4),
//! end to end against a real Postgres: a person makes one in Settings, its
//! token passes `/auth/verify` as its owner with `X-Auth-Service-Account`,
//! `/v1/iam/effective` narrows the owner's permissions by its policies, and
//! rotation, disabling, expiry, a locked owner and removal refuse it; every
//! change is audited, the token is answered once and recorded nowhere; a
//! token cannot manage service accounts, end sessions or pass the core's
//! admin API beyond its policies; its uses are limited. Needs Docker.

use std::sync::Arc;
use std::time::Duration;

use application::{PlatformService, UpdatesService};
use auth_gateway::{
    AdminRepository, AuditService, AuthorizationServer, LoginService, ModuleClientsRequest,
    NewAdmin, PasswordHasher, SessionService, TokenRequest,
};
use axum::body::Body;
use axum::http::{header, HeaderMap, Request, StatusCode};
use domain::{Email, Role};
use iam::Statement;
use infrastructure::oidc::{Ed25519Signer, PgAuthorizationCodes, PgOidcClients};
use infrastructure::{
    Argon2Hasher, Argon2Params, OAuthSecrets, PgAdminRepository, PgAuditRepository,
    PgIpLockoutStore, PgMaintenanceStore, PgPlatformRepository, PgServiceTokens,
    PgSessionRepository, ResetTokenAdapter, SecureRandomTokens, ServiceTokenMint, SystemClock,
};
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;

#[path = "../../server/src/updates_wiring.rs"]
mod updates_wiring;
use updates_wiring::Store;

const PASSWORD: &str = "Str0ngEnoughPass";
const MACHINE_SECRET: &str = "machine-secret-0123456789abcde";
const LAND: &str = "quality:LandFiles";
const VIEW: &str = "quality:ViewSources";

/// The quality module as the agent tells it: landing files on a source,
/// and viewing sources.
fn quality() -> Value {
    let action = |name: &str| {
        json!({ "name": name, "resource": "source",
                "description": { "en": "Do it", "es": "Hacerlo" } })
    };
    json!([{ "name": "quality", "version": "1.4.0", "route_path": "/quality",
             "permissions": { "actions": [action(LAND), action(VIEW)], "policies": [] } }])
}

struct World {
    pool: PgPool,
    app: axum::Router,
    v1: axum::Router,
    provider: AuthorizationServer,
    platform: PlatformService,
    ids: Ids,
}

struct Ids {
    root: String,
    ana: String,
}

async fn world(pool: &PgPool, limit: u32) -> World {
    let admins: Arc<dyn AdminRepository> = Arc::new(PgAdminRepository::new(pool.clone()));
    let hasher = Argon2Hasher::new(Argon2Params::owasp_default()).unwrap();
    let mut ids = Vec::new();
    for (email, role) in [
        ("root@empresa.com", Role::admin()),
        ("ana@empresa.com", Role::parse("user").unwrap()),
        ("luis@empresa.com", Role::parse("user").unwrap()),
    ] {
        let id = admins
            .insert(&NewAdmin {
                email: Email::parse(email).unwrap(),
                password_hash: hasher.hash(PASSWORD).await.unwrap(),
                role,
            })
            .await
            .unwrap();
        ids.push(id.as_str().to_string());
    }
    let updates = UpdatesService::new(Arc::new(Store(PgMaintenanceStore::new(pool.clone()))));
    updates
        .set_modules(serde_json::from_value(quality()).unwrap())
        .await
        .unwrap();
    let platform = PlatformService::new(Arc::new(PgPlatformRepository::new(pool.clone())))
        .with_tokens(Arc::new(ServiceTokenMint))
        .with_updates(updates.clone());
    let root = platform.actor(&ids[0], &Role::admin(), None).await.unwrap();
    // Ana views every source and lands on any; her ETL's token, only on
    // `ventas`.
    for (name, statements) in [
        (
            "ana-sources",
            vec![Statement::allow(&[LAND, VIEW], &["source/*"])],
        ),
        (
            "land-ventas",
            vec![Statement::allow(&[LAND], &["source/ventas"])],
        ),
    ] {
        platform
            .put_policy(&root, name, "", statements)
            .await
            .unwrap();
    }
    platform
        .set_user_policies(&root, &ids[1], &["ana-sources".to_string()])
        .await
        .unwrap();
    let login = LoginService::new(
        admins.clone(),
        Arc::new(PgIpLockoutStore::new(pool.clone())),
        Arc::new(hasher),
        Arc::new(SystemClock),
        auth_gateway::LockoutPolicy::recommended(),
    );
    let sessions = SessionService::new(
        Arc::new(PgSessionRepository::new(pool.clone())),
        Arc::new(SecureRandomTokens),
        Arc::new(SystemClock),
        auth_gateway::SessionPolicy::recommended(),
    )
    .with_service_tokens(Arc::new(PgServiceTokens::new(pool.clone())))
    .with_service_token_limit(api::rate_limit::RateLimitConfig {
        max_requests: limit,
        window: Duration::from_secs(60),
    });
    let audit = AuditService::new(Arc::new(PgAuditRepository::new(pool.clone())));
    let app = api::auth::routes(
        login,
        sessions.clone(),
        audit.clone(),
        api::rate_limit::RateLimitConfig {
            max_requests: 100,
            window: Duration::from_secs(60),
        },
    )
    .merge(api::session::routes(
        sessions.clone(),
        audit.clone(),
        admins.clone(),
        api::session::AppVersion {
            version: "test",
            commit: None,
        },
    ))
    .merge(api::verify::routes(sessions.clone(), admins.clone()))
    .merge(api::iam::routes(platform.clone(), sessions, audit));
    let provider = provider(pool, &platform).await;
    let v1 = api::platform_v1::routes(Some(provider.clone()), updates);
    World {
        pool: pool.clone(),
        app,
        v1,
        provider,
        platform,
        ids: Ids {
            root: ids[0].clone(),
            ana: ids[1].clone(),
        },
    }
}

async fn provider(pool: &PgPool, platform: &PlatformService) -> AuthorizationServer {
    let signer = Ed25519Signer::from_pkcs8_base64(&Ed25519Signer::generate().unwrap()).unwrap();
    let provider = AuthorizationServer::new(
        Arc::new(PgOidcClients::new(pool.clone())),
        Arc::new(PgAuthorizationCodes::new(pool.clone())),
        Arc::new(ResetTokenAdapter),
        Arc::new(OAuthSecrets),
        Arc::new(signer),
        Arc::new(PgAdminRepository::new(pool.clone())),
        Arc::new(SystemClock),
        "https://qd.example.com/api",
    )
    .with_actions(api::iam::action_holder(platform.clone()));
    let body: ModuleClientsRequest = serde_json::from_value(json!({ "machine": {
        "capabilities": [], "audiences": ["core"], "secret": MACHINE_SECRET } }))
    .unwrap();
    provider
        .put_module_clients("quality", &body, "https://qd.example.com")
        .await
        .unwrap();
    provider
}

async fn machine_token(provider: &AuthorizationServer) -> String {
    let request = TokenRequest {
        grant_type: Some("client_credentials".into()),
        client_id: Some("quality-machine".into()),
        client_secret: Some(MACHINE_SECRET.into()),
        audience: Some(api::platform_v1::AUDIENCE.into()),
        ..TokenRequest::default()
    };
    provider.token(&request).await.unwrap().access_token
}

async fn send(app: &axum::Router, req: Request<Body>) -> (StatusCode, HeaderMap, Value) {
    let response = app.clone().oneshot(req).await.unwrap();
    let (status, headers) = (response.status(), response.headers().clone());
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        headers,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A person's browser: the session and CSRF cookies, and the CSRF value.
struct Browser {
    cookies: String,
    csrf: String,
}

async fn sign_in(app: &axum::Router, email: &str) -> Browser {
    let (status, headers, _) = send(
        app,
        Request::post("/auth/login")
            .header("content-type", "application/json")
            .header("x-forwarded-for", "203.0.113.7")
            .body(Body::from(
                json!({"email": email, "password": PASSWORD}).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cookies: Vec<String> = headers
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_string())
        .collect();
    let csrf = cookies
        .iter()
        .find_map(|c| c.strip_prefix("csrf="))
        .unwrap()
        .to_string();
    Browser {
        cookies: cookies.join("; "),
        csrf,
    }
}

/// A call to the core's API from a browser (cookie and CSRF).
fn by(browser: &Browser, method: &str, path: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::COOKIE, &browser.cookies)
        .header("x-csrf-token", &browser.csrf)
        .header("content-type", "application/json")
        .header(header::USER_AGENT, "settings-test")
        .body(Body::from(body.to_string()))
        .unwrap()
}

/// A call with a service account's token (a body any route here takes).
fn with_token(token: &str, method: &str, path: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(r#"{"name": "another", "locale": "en"}"#))
        .unwrap()
}

/// What Traefik asks the gate for a module's route.
fn at_gate(token: Option<&str>, cookies: Option<&str>) -> Request<Body> {
    let mut r = Request::get("/auth/verify")
        .header("x-forwarded-method", "PUT")
        .header(
            "x-forwarded-uri",
            "/quality/sources/ventas/files/diario/a.csv",
        )
        .header(header::ACCEPT, "text/html");
    if let Some(t) = token {
        r = r.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    if let Some(c) = cookies {
        r = r.header(header::COOKIE, c);
    }
    r.body(Body::empty()).unwrap()
}

async fn gate(w: &World, token: &str) -> StatusCode {
    send(&w.app, at_gate(Some(token), None)).await.0
}

/// Ana's ETL account, made from her Settings: (id, token).
async fn ana_etl(w: &World, ana: &Browser) -> (String, String) {
    let (status, headers, body) = send(
        &w.app,
        by(
            ana,
            "POST",
            "/iam/service-accounts",
            json!({"name": "etl-ventas", "policies": ["land-ventas"]}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(body["name"], "etl-ventas");
    (
        body["id"].as_str().unwrap().to_string(),
        body["token"].as_str().unwrap().to_string(),
    )
}

/// An audit row: event type, who, service account, resource, user agent.
type AuditRow = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

#[tokio::test]
async fn a_token_passes_a_modules_gate_as_its_owner_narrowed_by_its_policies() {
    let db = testkit::spawn_test_db().await;
    let w = world(&db.pool, 1000).await;
    let ana = sign_in(&w.app, "ana@empresa.com").await;
    let (sa, token) = ana_etl(&w, &ana).await;

    // The list never carries the token.
    let (status, _, list) = send(&w.app, by(&ana, "GET", "/iam/service-accounts", json!({}))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list[0]["id"], json!(sa));
    assert!(list[0].get("token").is_none() && list[0].get("secret_hash").is_none());
    assert_eq!(list[0]["disabled_at"], Value::Null);
    assert!(!list.to_string().contains(token.split_once('.').unwrap().1));

    // At the gate: its owner, and the service account.
    let (status, headers, _) = send(&w.app, at_gate(Some(&token), None)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(headers["x-auth-user"], w.ids.ana.as_str());
    assert_eq!(headers["x-auth-email"], "ana@empresa.com");
    assert_eq!(headers["x-auth-role"], "user");
    assert_eq!(headers["x-auth-service-account"], sa.as_str());
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");

    // A person's session: the header goes, empty, so a client's own does
    // not reach the module; another kind of bearer leaves the cookie to
    // decide.
    for bearer in [None, Some("eyJhbGciOi.eyJzdWIi.sig")] {
        let (status, headers, _) = send(&w.app, at_gate(bearer, Some(&ana.cookies))).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(headers["x-auth-service-account"], "");
    }
    // A wrong secret: 401, never a sign-in page; a token never passes a role.
    let (key, secret) = token.split_once('.').unwrap();
    let wrong = format!("{key}.{}", secret.chars().rev().collect::<String>());
    let (status, headers, _) = send(&w.app, at_gate(Some(&wrong), None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(headers.get(header::LOCATION).is_none());
    let role = Request::get("/auth/verify?role=user")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&w.app, role).await.0, StatusCode::FORBIDDEN);

    drop(db);
}

#[tokio::test]
async fn a_module_learns_what_the_token_may_through_iam_effective() {
    let db = testkit::spawn_test_db().await;
    let w = world(&db.pool, 1000).await;
    let ana = sign_in(&w.app, "ana@empresa.com").await;
    let (sa, _) = ana_etl(&w, &ana).await;

    // What the module learns: the token lands on `ventas` only, and does
    // not view; Ana herself does both.
    let core = machine_token(&w.provider).await;
    let ask = |path: String| {
        Request::get(path)
            .header(header::AUTHORIZATION, format!("Bearer {core}"))
            .body(Body::empty())
            .unwrap()
    };
    let path = format!(
        "/v1/iam/effective?subject={}&service_account={sa}",
        w.ids.ana
    );
    let (status, _, body) = send(&w.v1, ask(path)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["service_account"], json!(sa));
    assert_eq!(body["actions"], json!([LAND]));
    let both = |b: &Value, action: &str, resource: &str| {
        let own: Vec<Statement> = serde_json::from_value(b["statements"].clone()).unwrap();
        let person = b["everything"] == json!(true)
            || iam::Permissions::from_statements(own).can(action, resource);
        let ceiling = match &b["ceiling"] {
            Value::Null => true,
            c => iam::Permissions::from_statements(serde_json::from_value(c.clone()).unwrap())
                .can(action, resource),
        };
        person && ceiling
    };
    assert!(both(&body, LAND, "source/ventas"));
    assert!(!both(&body, LAND, "source/cartera"));
    assert!(!both(&body, VIEW, "source/ventas"));
    let (_, _, person) = send(
        &w.v1,
        ask(format!("/v1/iam/effective?subject={}", w.ids.ana)),
    )
    .await;
    assert_eq!(person["actions"], json!([LAND, VIEW]));
    assert!(person.get("ceiling").is_none());
    // Not hers, or no such one: 404.
    for path in [
        format!(
            "/v1/iam/effective?subject={}&service_account={sa}",
            w.ids.root
        ),
        format!(
            "/v1/iam/effective?subject={}&service_account=00000000-0000-0000-0000-000000000000",
            w.ids.ana
        ),
        format!(
            "/v1/iam/effective?subject={}&service_account=nope",
            w.ids.ana
        ),
    ] {
        assert_eq!(
            send(&w.v1, ask(path.clone())).await.0,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }

    // Disabled: refused at the gate and by `iam/effective`.
    let (status, _, _) = send(
        &w.app,
        by(
            &ana,
            "POST",
            &format!("/iam/service-accounts/{sa}/disable"),
            json!({}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let path = format!(
        "/v1/iam/effective?subject={}&service_account={sa}",
        w.ids.ana
    );
    assert_eq!(send(&w.v1, ask(path)).await.0, StatusCode::NOT_FOUND);
    drop(db);
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // one account's whole life, in order
async fn rotation_disabling_expiry_a_locked_owner_and_removal_refuse_the_token() {
    let db = testkit::spawn_test_db().await;
    let w = world(&db.pool, 1000).await;
    let ana = sign_in(&w.app, "ana@empresa.com").await;
    let (sa, first) = ana_etl(&w, &ana).await;
    assert_eq!(gate(&w, &first).await, StatusCode::NO_CONTENT);

    // Rotated: the old token refused at once, the new one taken.
    let path = |what: &str| format!("/iam/service-accounts/{sa}{what}");
    let (status, headers, body) = send(&w.app, by(&ana, "POST", &path("/rotate"), json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    let second = body["token"].as_str().unwrap().to_string();
    assert_ne!(second, first);
    assert_eq!(gate(&w, &first).await, StatusCode::UNAUTHORIZED);
    assert_eq!(gate(&w, &second).await, StatusCode::NO_CONTENT);

    // Disabled, disabled again (nothing more recorded), enabled.
    for _ in 0..2 {
        let (status, _, _) = send(&w.app, by(&ana, "POST", &path("/disable"), json!({}))).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }
    assert_eq!(gate(&w, &second).await, StatusCode::UNAUTHORIZED);
    let (status, _, _) = send(&w.app, by(&ana, "POST", &path("/enable"), json!({}))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(gate(&w, &second).await, StatusCode::NO_CONTENT);

    // Expired.
    let set = |sql: &'static str| {
        let pool = w.pool.clone();
        let sa = sa.clone();
        async move {
            sqlx::query(sql).bind(&sa).execute(&pool).await.unwrap();
        }
    };
    set("UPDATE service_accounts SET expires_at = now() - interval '1 second' WHERE id = $1::uuid")
        .await;
    assert_eq!(gate(&w, &second).await, StatusCode::UNAUTHORIZED);
    set("UPDATE service_accounts SET expires_at = NULL WHERE id = $1::uuid").await;
    assert_eq!(gate(&w, &second).await, StatusCode::NO_CONTENT);
    // Its owner locked.
    set(
        "UPDATE admin_users SET locked_until = now() + interval '1 hour'
          WHERE id = (SELECT owner_id FROM service_accounts WHERE id = $1::uuid)",
    )
    .await;
    assert_eq!(gate(&w, &second).await, StatusCode::UNAUTHORIZED);
    set("UPDATE admin_users SET locked_until = NULL
          WHERE id = (SELECT owner_id FROM service_accounts WHERE id = $1::uuid)")
    .await;
    assert_eq!(gate(&w, &second).await, StatusCode::NO_CONTENT);
    let used: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT last_used_at FROM service_accounts WHERE id = $1::uuid")
            .bind(&sa)
            .fetch_one(&w.pool)
            .await
            .unwrap();
    assert!(used.is_some(), "its last use is kept");

    // Someone else's: not found for Luis; an administrator may disable it.
    let luis = sign_in(&w.app, "luis@empresa.com").await;
    let (status, _, _) = send(&w.app, by(&luis, "POST", &path("/rotate"), json!({}))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let root = sign_in(&w.app, "root@empresa.com").await;
    let (status, _, _) = send(&w.app, by(&root, "POST", &path("/disable"), json!({}))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _, _) = send(&w.app, by(&root, "POST", &path("/enable"), json!({}))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // Removed.
    let (status, _, _) = send(&w.app, by(&ana, "DELETE", &path(""), json!({}))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(gate(&w, &second).await, StatusCode::UNAUTHORIZED);

    // Every change audited, by whom, on which account, in the request; the
    // tokens nowhere.
    let rows: Vec<AuditRow> = sqlx::query_as(
        "SELECT event_type, admin_id::text, service_account, resource, user_agent
               FROM admin_audit_events WHERE event_type LIKE 'service_account_%'
              ORDER BY chain_seq",
    )
    .fetch_all(&w.pool)
    .await
    .unwrap();
    let kinds: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "service_account_created",
            "service_account_rotated",
            "service_account_disabled",
            "service_account_enabled",
            "service_account_disabled",
            "service_account_enabled",
            "service_account_deleted",
        ]
    );
    assert!(rows.iter().all(|r| r.2.as_deref() == Some(sa.as_str())));
    assert!(rows
        .iter()
        .all(|r| r.3.as_deref() == Some("service-account/ana@empresa.com/etl-ventas")));
    assert_eq!(rows[4].1.as_deref(), Some(w.ids.root.as_str()));
    assert_eq!(rows[0].4.as_deref(), Some("settings-test"));
    for token in [&first, &second] {
        let secret = token.split_once('.').unwrap().1;
        let found: i64 = sqlx::query_scalar(
            "SELECT (SELECT count(*) FROM admin_audit_events a
                      WHERE row_to_json(a)::text LIKE '%' || $1 || '%')
                  + (SELECT count(*) FROM service_accounts s
                      WHERE row_to_json(s)::text LIKE '%' || $1 || '%')",
        )
        .bind(secret)
        .fetch_one(&w.pool)
        .await
        .unwrap();
        assert_eq!(found, 0);
    }
    drop(db);
}

#[tokio::test]
async fn a_token_cannot_manage_accounts_end_sessions_or_pass_its_policies() {
    let db = testkit::spawn_test_db().await;
    let w = world(&db.pool, 1000).await;
    let ana = sign_in(&w.app, "ana@empresa.com").await;
    let (sa, token) = ana_etl(&w, &ana).await;

    // It reads who it is, but changes neither service accounts nor its
    // owner's session or profile.
    let (status, _, me) = send(&w.app, with_token(&token, "GET", "/auth/me")).await;
    assert_eq!(status, StatusCode::OK, "{me}");
    for (method, path) in [
        ("POST", "/iam/service-accounts".to_string()),
        ("POST", format!("/iam/service-accounts/{sa}/rotate")),
        ("POST", format!("/iam/service-accounts/{sa}/enable")),
        ("DELETE", format!("/iam/service-accounts/{sa}")),
        ("POST", "/auth/logout".to_string()),
        ("PUT", "/auth/me/locale".to_string()),
    ] {
        let (status, _, _) = send(&w.app, with_token(&token, method, &path)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}");
    }

    // An administrator's token narrowed to auditing: no IAM change through
    // the core's own API.
    let root = w
        .platform
        .actor(&w.ids.root, &Role::admin(), None)
        .await
        .unwrap();
    let audit_only = w
        .platform
        .create_service_account(&root, "audit-export", &["auditor".to_string()], None)
        .await
        .unwrap();
    let put = Request::put("/iam/policies/everything")
        .header(header::AUTHORIZATION, format!("Bearer {}", audit_only.token))
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"description": "", "statements": [{"effect": "Allow", "actions": ["*"], "resources": ["*"]}]})
                .to_string(),
        ))
        .unwrap();
    assert_eq!(send(&w.app, put).await.0, StatusCode::FORBIDDEN);
    let (status, _, _) = send(&w.app, with_token(&audit_only.token, "GET", "/iam/users")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    drop(db);
}

#[tokio::test]
async fn a_tokens_uses_are_limited() {
    let db = testkit::spawn_test_db().await;
    let w = world(&db.pool, 3).await;
    let ana = sign_in(&w.app, "ana@empresa.com").await;
    let (_, token) = ana_etl(&w, &ana).await;
    for _ in 0..3 {
        assert_eq!(gate(&w, &token).await, StatusCode::NO_CONTENT);
    }
    let (status, headers, _) = send(&w.app, at_gate(Some(&token), None)).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(headers.contains_key(header::RETRY_AFTER));
    // The core's API counts with it.
    let (status, _, _) = send(&w.app, with_token(&token, "GET", "/auth/me")).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    drop(db);
}
