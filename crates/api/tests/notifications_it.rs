//! The notifications (decision 0113) end to end on an ephemeral PostgreSQL:
//! a module writes keyed operations (`PUT /v1/notifications/{key}`, its
//! own keys and actions only), people see what their permissions allow
//! (`GET /notifications`), read and dismiss them, the stream delivers each
//! change live and replays what a reconnecting browser missed, and the
//! retention deletes finished ones after 3 days. Needs Docker.

use std::sync::Arc;
use std::time::Duration;

use application::notifications::NotificationsService;
use application::{HealthService, PlatformService, UpdatesService};
use auth_gateway::{
    AuditService, AuthorizationServer, BootstrapService, LoginService, ModuleClientsRequest,
    SessionService, TokenRequest,
};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use futures_util::StreamExt;
use infrastructure::oidc::{Ed25519Signer, PgAuthorizationCodes, PgOidcClients};
use infrastructure::{
    Argon2Hasher, Argon2Params, OAuthSecrets, PgAdminRepository, PgAuditRepository, PgHealthCheck,
    PgIpLockoutStore, PgMaintenanceStore, PgNotifications, PgPlatformRepository,
    PgSessionRepository, ResetTokenAdapter, SecureRandomTokens, SystemClock,
};
use serde_json::{json, Value};
use tower::ServiceExt;

#[path = "../../server/src/updates_wiring.rs"]
mod updates_wiring;
use updates_wiring::Store;

const ADMIN: &str = "admin@example.com";
const VIEWER: &str = "viewer@example.com";
const PASSWORD: &str = "Str0ngEnoughPassphrase!";
const SECRET: &str = "machine-secret-0123456789abcde";

struct World {
    app: axum::Router,
    token: String,
    pool: sqlx::PgPool,
    platform: PlatformService,
    updates: UpdatesService,
    provider: AuthorizationServer,
}

fn quality_module() -> Value {
    json!([{ "name": "quality", "version": "1.0.0",
        "permissions": {
            "actions": [{ "name": "quality:ViewResults", "resource": "dataset",
                          "description": { "en": "See results", "es": "Ver resultados" } },
                        { "name": "quality:ManageSources", "resource": "source",
                          "description": { "en": "Manage sources", "es": "Gestionar fuentes" } }],
            "policies": [] } }])
}

async fn world(pool: &sqlx::PgPool) -> World {
    let admins = Arc::new(PgAdminRepository::new(pool.clone()));
    let signer = Ed25519Signer::from_pkcs8_base64(&Ed25519Signer::generate().unwrap()).unwrap();
    let provider = AuthorizationServer::new(
        Arc::new(PgOidcClients::new(pool.clone())),
        Arc::new(PgAuthorizationCodes::new(pool.clone())),
        Arc::new(ResetTokenAdapter),
        Arc::new(OAuthSecrets),
        Arc::new(signer),
        admins.clone(),
        Arc::new(SystemClock),
        "https://qd.example.com/api",
    );
    let bell = Arc::new(PgNotifications::new(pool.clone()));
    let updates = UpdatesService::new(Arc::new(Store(PgMaintenanceStore::new(pool.clone()))))
        .with_notifications(bell.clone());
    updates
        .set_modules(serde_json::from_value(quality_module()).unwrap())
        .await
        .unwrap();
    let body: ModuleClientsRequest = serde_json::from_value(json!({ "machine": {
        "capabilities": [], "audiences": ["core"], "secret": SECRET } }))
    .unwrap();
    provider
        .put_module_clients("quality", &body, "https://qd.example.com")
        .await
        .unwrap();
    let request = TokenRequest {
        grant_type: Some("client_credentials".into()),
        client_id: Some("quality-machine".into()),
        client_secret: Some(SECRET.into()),
        audience: Some(api::platform_v1::AUDIENCE.into()),
        ..TokenRequest::default()
    };
    let token = provider.token(&request).await.unwrap().access_token;

    let platform = PlatformService::new(Arc::new(PgPlatformRepository::new(pool.clone())))
        .with_updates(updates.clone());
    let sessions = SessionService::new(
        Arc::new(PgSessionRepository::new(pool.clone())),
        Arc::new(SecureRandomTokens),
        Arc::new(SystemClock),
        auth_gateway::SessionPolicy::recommended(),
    );
    let login = LoginService::new(
        admins.clone(),
        Arc::new(PgIpLockoutStore::new(pool.clone())),
        Arc::new(Argon2Hasher::new(Argon2Params::owasp_default()).unwrap()),
        Arc::new(SystemClock),
        auth_gateway::LockoutPolicy::recommended(),
    );
    let service = NotificationsService::new(bell).with_installed(Arc::new(updates.clone()));
    let woken = service.clone();
    infrastructure::permission_notices::spawn_channel_listener(
        pool.clone(),
        infrastructure::notifications_repo::CHANNEL,
        move |p| woken.notified(p),
    );
    let app = api::router(
        HealthService::new(Arc::new(PgHealthCheck::new(pool.clone()))),
        login,
        sessions.clone(),
        AuditService::new(Arc::new(PgAuditRepository::new(pool.clone()))),
        admins,
        None,
        platform.clone(),
        None,
        None,
        None,
        &[],
        api::rate_limit::RateLimitConfig {
            max_requests: 1000,
            window: Duration::from_secs(60),
        },
    )
    .merge(api::notifications::routes(service.clone(), sessions))
    .merge(api::notifications_v1::routes(
        Some(provider.clone()),
        service,
        Some(updates.clone()),
    ))
    .layer(axum::Extension(api::iam::resolver(platform.clone())));
    World {
        app,
        token,
        pool: pool.clone(),
        platform,
        updates,
        provider,
    }
}

/// The first admin, and a person with the `user` role and the same password.
/// The first administrator's id (its policies are read: decision 0114).
async fn admin_id(pool: &sqlx::PgPool) -> String {
    sqlx::query_scalar("SELECT id::text FROM admin_users WHERE email = $1")
        .bind(ADMIN)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn seed(pool: &sqlx::PgPool) -> String {
    let hasher = Arc::new(Argon2Hasher::new(Argon2Params::owasp_default()).unwrap());
    BootstrapService::new(
        Arc::new(PgAdminRepository::new(pool.clone())),
        hasher,
        auth_gateway::PasswordPolicy::recommended(),
    )
    .create_first_admin(ADMIN, PASSWORD)
    .await
    .unwrap();
    sqlx::raw_sql(
        "CREATE TEMP TABLE other AS SELECT * FROM admin_users; \
         UPDATE other SET id = gen_random_uuid(), email = 'viewer@example.com', role = 'user'; \
         INSERT INTO admin_users SELECT * FROM other; \
         DROP TABLE other;",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query_scalar("SELECT id::text FROM admin_users WHERE email = $1")
        .bind(VIEWER)
        .fetch_one(pool)
        .await
        .unwrap()
}

struct Browser {
    cookie: String,
    csrf: String,
}

async fn sign_in(app: &axum::Router, email: &str) -> Browser {
    let body = json!({"email": email, "password": PASSWORD}).to_string();
    let response = app
        .clone()
        .oneshot(
            Request::post("/auth/login")
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK, "login {email}");
    let mut session = String::new();
    let mut csrf = String::new();
    for v in response.headers().get_all("set-cookie") {
        let pair = v.to_str().unwrap().split(';').next().unwrap();
        if let Some(s) = pair.strip_prefix("session=") {
            session = s.into();
        }
        if let Some(c) = pair.strip_prefix("csrf=") {
            csrf = c.into();
        }
    }
    Browser {
        cookie: format!("session={session}; csrf={csrf}"),
        csrf,
    }
}

async fn as_person(w: &World, who: &Browser, method: &str, uri: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("cookie", &who.cookie)
        .header("x-csrf-token", &who.csrf)
        .body(Body::empty())
        .unwrap();
    read(w.app.clone().oneshot(request).await.unwrap()).await
}

async fn as_module(w: &World, method: &str, key: &str, body: Option<Value>) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(format!("/v1/notifications/{key}"))
        .header("authorization", format!("Bearer {}", w.token))
        .header("content-type", "application/json")
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
        .unwrap();
    read(w.app.clone().oneshot(request).await.unwrap()).await
}

async fn read(response: axum::response::Response) -> (StatusCode, Value) {
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn cut(state: &str, audience: Value) -> Value {
    json!({ "state": state, "title": {"es": "Corte de clientes", "en": "Customers' cut"},
            "progress": {"stage": {"es": "Extrayendo", "en": "Extracting"}, "step": 2, "steps": 5},
            "link": "/apps/quality/datasets/clientes", "audience": audience })
}

fn on_clientes() -> Value {
    json!({"action": "quality:ViewResults", "resource": "dataset/clientes"})
}

#[path = "notifications_it/stream.rs"]
mod stream;

#[tokio::test]
#[allow(clippy::too_many_lines)] // one story: write, refuse, see, lose, read, dismiss
async fn a_module_writes_keyed_operations_people_see_by_permission() {
    let db = testkit::spawn_test_db().await;
    let viewer_id = seed(&db.pool).await;
    let w = world(&db.pool).await;
    let admin = sign_in(&w.app, ADMIN).await;
    let viewer = sign_in(&w.app, VIEWER).await;

    // Its own keys and actions only; texts in both languages; a shell path.
    let key = "quality:cut:42";
    let (status, made) = as_module(&w, "PUT", key, Some(cut("running", on_clientes()))).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["changed"], json!(true));
    let (status, again) = as_module(&w, "PUT", key, Some(cut("running", on_clientes()))).await;
    assert_eq!(
        (status, again["changed"].clone()),
        (StatusCode::OK, json!(false))
    );
    assert_eq!(again["id"], made["id"], "one row per key");
    for (k, body, why) in [
        (
            "core:update:9",
            cut("running", on_clientes()),
            "key: producer",
        ),
        (
            key,
            cut(
                "running",
                json!({"action": "admin:ManageUsers", "resource": "*"}),
            ),
            "audience.action: not_own",
        ),
        (
            key,
            json!({"state": "done", "title": {"es": "x"}, "audience": "admin"}),
            "body: invalid",
        ),
    ] {
        let (status, refused) = as_module(&w, "PUT", k, Some(body)).await;
        assert_eq!(
            (status, refused["error"].clone()),
            (StatusCode::UNPROCESSABLE_ENTITY, json!(why))
        );
    }
    let mut far = cut("running", on_clientes());
    far["link"] = json!("//evil.example");
    let (status, _) = as_module(&w, "PUT", key, Some(far)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // The admin sees it; the viewer, without the permission, does not.
    let (_, list) = as_person(&w, &admin, "GET", "/notifications").await;
    assert_eq!(list["unread"], json!(1));
    let item = &list["items"][0];
    assert_eq!(item["key"], json!(key));
    assert_eq!(item["progress"]["stage"]["en"], json!("Extracting"));
    assert_eq!(item["personal"]["read_at"], Value::Null);
    let (_, list) = as_person(&w, &viewer, "GET", "/notifications").await;
    assert_eq!(list["items"].as_array().unwrap().len(), 0);

    // Given the permission, the viewer sees it; taken away, gone again.
    let root = w
        .platform
        .actor(&admin_id(&w.pool).await, &domain::Role::admin(), None)
        .await
        .unwrap();
    w.platform
        .put_policy(
            &root,
            "see-clientes",
            "",
            vec![iam::Statement::allow(
                &["quality:ViewResults"],
                &["dataset/clientes"],
            )],
        )
        .await
        .unwrap();
    w.platform
        .set_user_policies(&root, &viewer_id, &["see-clientes".into()])
        .await
        .unwrap();
    let (_, list) = as_person(&w, &viewer, "GET", "/notifications").await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    w.platform
        .set_user_policies(&root, &viewer_id, &[])
        .await
        .unwrap();
    let (_, list) = as_person(&w, &viewer, "GET", "/notifications").await;
    assert_eq!(list["items"].as_array().unwrap().len(), 0);

    // Read: no longer unread; it failed after: unread again.
    let id = item["id"].as_str().unwrap().to_string();
    let (status, _) = as_person(&w, &admin, "POST", &format!("/notifications/{id}/read")).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, list) = as_person(&w, &admin, "GET", "/notifications").await;
    assert_eq!(list["unread"], json!(0));
    let (_, done) = as_module(&w, "PUT", key, Some(cut("failed", on_clientes()))).await;
    assert_eq!(done["changed"], json!(true));
    let (_, list) = as_person(&w, &admin, "GET", "/notifications").await;
    assert_eq!(list["unread"], json!(1));

    // Read all; dismissed: hidden for that person only.
    as_module(
        &w,
        "PUT",
        "quality:cut:43",
        Some(cut("done", json!("admin"))),
    )
    .await;
    let (status, _) = as_person(&w, &admin, "POST", "/notifications/read-all").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, list) = as_person(&w, &admin, "GET", "/notifications").await;
    assert_eq!(
        (
            list["unread"].clone(),
            list["items"].as_array().unwrap().len()
        ),
        (json!(0), 2)
    );
    as_person(&w, &admin, "POST", &format!("/notifications/{id}/dismiss")).await;
    let (_, list) = as_person(&w, &admin, "GET", "/notifications").await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);

    // Removed by its module: gone from the list.
    let (status, _) = as_module(&w, "DELETE", "quality:cut:43", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, list) = as_person(&w, &admin, "GET", "/notifications").await;
    assert_eq!(list["items"].as_array().unwrap().len(), 0);

    // Without a session, nothing; writes need the CSRF header.
    let (status, _) = read(
        w.app
            .clone()
            .oneshot(Request::get("/notifications").body(Body::empty()).unwrap())
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn finished_ones_go_after_three_days_running_ones_stay() {
    use domain::notifications::NotificationStore as _;
    let db = testkit::spawn_test_db().await;
    seed(&db.pool).await;
    let w = world(&db.pool).await;
    let admin = sign_in(&w.app, ADMIN).await;
    as_module(
        &w,
        "PUT",
        "quality:cut:1",
        Some(cut("done", json!("admin"))),
    )
    .await;
    as_module(
        &w,
        "PUT",
        "quality:cut:2",
        Some(cut("running", json!("admin"))),
    )
    .await;
    as_module(
        &w,
        "PUT",
        "quality:cut:3",
        Some(cut("failed", json!("admin"))),
    )
    .await;
    sqlx::query("UPDATE notifications SET updated_at = now() - interval '4 days' WHERE key <> 'quality:cut:3'")
        .execute(&w.pool)
        .await
        .unwrap();
    // The list already leaves the old finished one out.
    let (_, list) = as_person(&w, &admin, "GET", "/notifications").await;
    let keys: Vec<&str> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, vec!["quality:cut:3", "quality:cut:2"]);
    let gone = PgNotifications::new(w.pool.clone()).purge().await.unwrap();
    assert_eq!(gone, 1);
    let left: Vec<String> = sqlx::query_scalar("SELECT key FROM notifications ORDER BY key")
        .fetch_all(&w.pool)
        .await
        .unwrap();
    assert_eq!(left, vec!["quality:cut:2", "quality:cut:3"]);
}

#[tokio::test]
async fn facts_are_kept_and_listed_in_order() {
    let db = testkit::spawn_test_db().await;
    seed(&db.pool).await;
    let w = world(&db.pool).await;
    let admin = sign_in(&w.app, ADMIN).await;
    let key = "quality:cut:7";
    let mut body = cut("done", json!("admin"));
    body["facts"] = json!([
        {"label": {"es": "Registros", "en": "Records"}, "value": "394619"},
        {"label": {"es": "Requiere", "en": "Requires"}, "value": ">=1.4.0, <1.5.0"},
    ]);
    let (status, made) = as_module(&w, "PUT", key, Some(body.clone())).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let (_, again) = as_module(&w, "PUT", key, Some(body.clone())).await;
    assert_eq!(
        again["changed"],
        json!(false),
        "the same facts change nothing"
    );
    let (_, list) = as_person(&w, &admin, "GET", "/notifications").await;
    let facts = &list["items"][0]["facts"];
    assert_eq!(facts[0]["label"]["en"], json!("Records"));
    assert_eq!(facts[0]["value"], json!("394619"));
    assert_eq!(facts[1]["value"], json!(">=1.4.0, <1.5.0"));

    // Other facts are a change; none at all, an empty list.
    body["facts"] = json!([{"label": {"es": "Registros", "en": "Records"}, "value": "1"}]);
    let (_, changed) = as_module(&w, "PUT", key, Some(body.clone())).await;
    assert_eq!(changed["changed"], json!(true));
    body.as_object_mut().unwrap().remove("facts");
    as_module(&w, "PUT", key, Some(body.clone())).await;
    let (_, list) = as_person(&w, &admin, "GET", "/notifications").await;
    assert_eq!(list["items"][0]["facts"], json!([]));

    // Refused like the other fields.
    for (facts, why) in [
        (
            json!([{"label": {"es": "R", "en": "R"}, "value": "<b>x</b>"}]),
            "facts.value: markup",
        ),
        (
            json!([{"label": {"es": "R", "en": ""}, "value": "x"}]),
            "facts.label: empty",
        ),
        (
            json!(vec![
                json!({"label": {"es": "R", "en": "R"}, "value": "x"});
                13
            ]),
            "facts: length",
        ),
    ] {
        body["facts"] = facts;
        let (status, refused) = as_module(&w, "PUT", key, Some(body.clone())).await;
        assert_eq!(
            (status, refused["error"].clone()),
            (StatusCode::UNPROCESSABLE_ENTITY, json!(why))
        );
    }
}

/// The next `event: notification` of a stream's body within `wait`, as
/// (id, data); `None` when none came.
pub(crate) async fn next_event(
    body: &mut axum::body::BodyDataStream,
    buffer: &mut String,
    wait: Duration,
) -> Option<(String, Value)> {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        while let Some(end) = buffer.find("\n\n") {
            let frame: String = buffer.drain(..end + 2).collect();
            let field = |name: &str| {
                frame
                    .lines()
                    .find_map(|l| l.strip_prefix(name).map(|v| v.trim().to_string()))
            };
            if field("event:").as_deref() == Some("notification") {
                let data = serde_json::from_str(&field("data:").unwrap()).unwrap();
                return Some((field("id:").unwrap_or_default(), data));
            }
        }
        let chunk = tokio::time::timeout_at(deadline, body.next())
            .await
            .ok()??;
        buffer.push_str(std::str::from_utf8(&chunk.unwrap()).unwrap());
    }
}

#[tokio::test]
async fn an_update_is_one_row_kept_with_the_agents_report() {
    let db = testkit::spawn_test_db().await;
    seed(&db.pool).await;
    let w = world(&db.pool).await;
    let admin = sign_in(&w.app, ADMIN).await;
    let viewer = sign_in(&w.app, VIEWER).await;
    let updates = UpdatesService::new(Arc::new(Store(PgMaintenanceStore::new(w.pool.clone()))));
    for phase in ["draining", "applying"] {
        let report = json!({"phase": phase, "installed_version": "1.4.1",
                            "target": {"version": "1.4.2"}});
        updates.report(report).await.unwrap();
    }
    let (_, list) = as_person(&w, &admin, "GET", "/notifications").await;
    let item = &list["items"][0];
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        (
            item["key"].clone(),
            item["state"].clone(),
            item["progress"]["step"].clone()
        ),
        (json!("core:update:1.4.2"), json!("running"), json!(3))
    );
    assert_eq!(item["link"], json!("/settings/updates"));
    let done = json!({"phase": "idle", "installed_version": "1.4.2",
        "last": {"kind": "updated", "version": "1.4.2", "from": "1.4.1",
                 "detail": "", "at": "2026-12-24T10:00:00Z"}});
    updates.report(done).await.unwrap();
    let (_, list) = as_person(&w, &admin, "GET", "/notifications").await;
    assert_eq!(list["items"][0]["state"], json!("done"));
    assert_eq!(
        list["items"][0]["title"]["es"],
        json!("Actualizada a la versión 1.4.2")
    );
    // Only who may manage updates.
    let (_, list) = as_person(&w, &viewer, "GET", "/notifications").await;
    assert_eq!(list["items"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn time_and_link_facts_keep_their_kind() {
    let db = testkit::spawn_test_db().await;
    seed(&db.pool).await;
    let w = world(&db.pool).await;
    let admin = sign_in(&w.app, ADMIN).await;
    let mut body = cut("running", on_clientes());
    body["facts"] = json!([
        {"label": {"es": "Desde", "en": "Since"}, "value": "2026-12-24T05:05:00-05:00", "kind": "time"},
        {"label": {"es": "Regla", "en": "Rule"}, "value": "/apps/observability/x", "kind": "link"},
        {"label": {"es": "Tabla", "en": "Table"}, "value": "clientes"}
    ]);
    let (status, made) = as_module(&w, "PUT", "quality:cut:7", Some(body.clone())).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let (_, list) = as_person(&w, &admin, "GET", "/notifications").await;
    let facts = &list["items"][0]["facts"];
    assert_eq!(
        facts[0]["value"],
        json!("2026-12-24T10:05:00Z"),
        "kept in UTC"
    );
    assert_eq!(facts[0]["kind"], json!("time"));
    assert_eq!(facts[1]["kind"], json!("link"));
    assert_eq!(facts[2].get("kind"), None, "a text says no kind");
    for (value, kind, why) in [
        ("yesterday", "time", "facts.value: time"),
        ("https://evil.example/", "link", "facts.value: link"),
        ("x", "html", "facts.kind: unknown"),
    ] {
        body["facts"] = json!([{"label": {"es": "A", "en": "A"}, "value": value, "kind": kind}]);
        let (status, refused) = as_module(&w, "PUT", "quality:cut:7", Some(body.clone())).await;
        assert_eq!(
            (status, refused["error"].clone()),
            (StatusCode::UNPROCESSABLE_ENTITY, json!(why))
        );
    }
}

#[tokio::test]
async fn a_removed_module_s_notifications_leave_and_it_may_not_write() {
    let db = testkit::spawn_test_db().await;
    seed(&db.pool).await;
    let w = world(&db.pool).await;
    let admin = sign_in(&w.app, ADMIN).await;
    let (status, _) = as_module(
        &w,
        "PUT",
        "quality:cut:1",
        Some(cut("running", on_clientes())),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, list) = as_person(&w, &admin, "GET", "/notifications").await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);

    // The agent's list no longer names it: its notifications leave.
    let other = json!([{ "name": "docs", "version": "1.0.0" }]);
    w.updates
        .set_modules(serde_json::from_value(other).unwrap())
        .await
        .unwrap();
    let (_, list) = as_person(&w, &admin, "GET", "/notifications").await;
    assert_eq!(list["items"].as_array().unwrap().len(), 0);
    let (status, refused) = as_module(
        &w,
        "PUT",
        "quality:cut:1",
        Some(cut("running", on_clientes())),
    )
    .await;
    assert_eq!(
        (status, refused["error"].clone()),
        (StatusCode::CONFLICT, json!("module: not_installed"))
    );
    let removed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM notifications WHERE producer = 'quality' AND removed_at IS NOT NULL",
    )
    .fetch_one(&w.pool)
    .await
    .unwrap();
    assert_eq!(removed, 1, "removed, so open panels drop it");

    // Installed again, it writes again.
    w.updates
        .set_modules(serde_json::from_value(quality_module()).unwrap())
        .await
        .unwrap();
    let (status, _) = as_module(&w, "PUT", "quality:cut:1", Some(cut("done", on_clientes()))).await;
    assert_eq!(status, StatusCode::OK);
}

/// Quality decision 0118: a module may name, as an audience, an action of a
/// module that relies on a capability it provides (the orchestrator shows
/// quality's process of a source to whoever holds `quality:ViewSources` on
/// it); never one of a module that does not.
#[tokio::test]
async fn a_module_names_the_action_of_a_module_that_relies_on_it() {
    let db = testkit::spawn_test_db().await;
    seed(&db.pool).await;
    let w = world(&db.pool).await;
    let action = |name: &str, kind: Option<&str>| {
        json!({ "name": name, "resource": kind,
                "description": { "en": "Do it", "es": "Hacerlo" } })
    };
    let modules = json!([
        { "name": "orchestrator", "version": "1.2.0", "provides": ["orchestration"],
          "permissions": { "actions": [action("orchestrator:ViewFlows", None)] } },
        { "name": "quality", "version": "1.4.0",
          "permissions": { "actions": [action("quality:ViewSources", Some("source"))] } },
        { "name": "docs", "version": "1.0.0",
          "permissions": { "actions": [action("docs:Read", None)] } },
    ]);
    w.updates
        .set_modules(serde_json::from_value(modules).unwrap())
        .await
        .unwrap();
    for (module, requires) in [
        ("orchestrator", json!([])),
        ("quality", json!(["orchestration"])),
        ("docs", json!([])),
    ] {
        let body: ModuleClientsRequest = serde_json::from_value(json!({ "machine": {
            "capabilities": [], "audiences": ["core"], "secret": SECRET,
            "requires": requires } }))
        .unwrap();
        w.provider
            .put_module_clients(module, &body, "https://qd.example.com")
            .await
            .unwrap();
    }
    let request = TokenRequest {
        grant_type: Some("client_credentials".into()),
        client_id: Some("orchestrator-machine".into()),
        client_secret: Some(SECRET.into()),
        audience: Some(api::platform_v1::AUDIENCE.into()),
        ..TokenRequest::default()
    };
    let token = w.provider.token(&request).await.unwrap().access_token;
    let put = |audience: Value| {
        let body = json!({ "state": "notice", "title": {"es": "Uno", "en": "One"},
                           "audience": audience });
        Request::builder()
            .method("PUT")
            .uri("/v1/notifications/orchestrator:skipped:1")
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    for (audience, want) in [
        (
            json!({"action": "quality:ViewSources", "resource": "source/s1"}),
            StatusCode::OK,
        ),
        (
            json!({"action": "orchestrator:ViewFlows", "resource": "*"}),
            StatusCode::OK,
        ),
        (
            json!({"action": "docs:Read", "resource": "*"}),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            json!({"action": "admin:ManageUsers", "resource": "*"}),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
    ] {
        let (status, body) =
            read(w.app.clone().oneshot(put(audience.clone())).await.unwrap()).await;
        assert_eq!(status, want, "{audience} {body}");
    }
}

/// An "all of" audience (migration 0063): two sources on one engine are
/// told to whoever may manage both, kept and read back as such.
#[tokio::test]
async fn an_all_of_audience_needs_every_permission() {
    let db = testkit::spawn_test_db().await;
    let viewer_id = seed(&db.pool).await;
    let w = world(&db.pool).await;
    let admin = sign_in(&w.app, ADMIN).await;
    let viewer = sign_in(&w.app, VIEWER).await;
    let both = json!({"all": [
        {"action": "quality:ManageSources", "resource": "source/a"},
        {"action": "quality:ManageSources", "resource": "source/b"}
    ]});
    let key = "quality:same-engine:a:b";
    let (status, made) = as_module(&w, "PUT", key, Some(cut("done", both.clone()))).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let (_, again) = as_module(&w, "PUT", key, Some(cut("done", both))).await;
    assert_eq!(again["changed"], json!(false), "kept as written");
    let (_, list) = as_person(&w, &admin, "GET", "/notifications").await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);

    let root = w
        .platform
        .actor(&admin_id(&w.pool).await, &domain::Role::admin(), None)
        .await
        .unwrap();
    let mut seen = Vec::new();
    for (name, resources) in [
        ("only-a", vec!["source/a"]),
        ("a-and-b", vec!["source/a", "source/b"]),
        ("every", vec!["source/*"]),
    ] {
        w.platform
            .put_policy(
                &root,
                name,
                "",
                vec![iam::Statement::allow(
                    &["quality:ManageSources"],
                    &resources,
                )],
            )
            .await
            .unwrap();
        w.platform
            .set_user_policies(&root, &viewer_id, &[name.into()])
            .await
            .unwrap();
        let (_, list) = as_person(&w, &viewer, "GET", "/notifications").await;
        seen.push(list["items"].as_array().unwrap().len());
    }
    assert_eq!(seen, vec![0, 1, 1]);

    // A single permission written over it is a plain one again.
    let one = json!({"action": "quality:ManageSources", "resource": "source/a"});
    let (_, changed) = as_module(&w, "PUT", key, Some(cut("done", one))).await;
    assert_eq!(changed["changed"], json!(true));
    let also: Option<Value> =
        sqlx::query_scalar("SELECT audience_also FROM notifications WHERE key = $1")
            .bind(key)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(also, None);
}
