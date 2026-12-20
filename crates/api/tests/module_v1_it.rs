//! What a module asks the core besides its events (decision 0107), end to
//! end on an ephemeral PostgreSQL: the platform's time zone, the accounts,
//! an invitation with the module's own policy and its activation link, the
//! mail to accounts only, and an entry of the module's in the audit log.
//! Needs Docker.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use application::{MailSlot, UpdatesService};
use auth_gateway::{
    AuthorizationServer, Mailer, ModuleClientsRequest, OutgoingMail, PasswordPolicy,
    PasswordResetService, TokenRequest,
};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use infrastructure::oidc::{Ed25519Signer, PgAuthorizationCodes, PgOidcClients};
use infrastructure::{
    Argon2Hasher, Argon2Params, OAuthSecrets, PgAdminRepository, PgAuditRepository,
    PgMaintenanceStore, PgPasswordResetStore, PgPlatformRepository, ResetTokenAdapter, SystemClock,
};
use serde_json::{json, Value};
use tower::ServiceExt;

#[path = "../../server/src/updates_wiring.rs"]
mod updates_wiring;
use updates_wiring::Store;

const SECRET: &str = "machine-secret-0123456789abcde";

/// What the mail slot was asked to send.
#[derive(Default)]
struct Sent(Mutex<Vec<OutgoingMail>>);

#[async_trait::async_trait]
impl Mailer for Sent {
    async fn send(&self, mail: &OutgoingMail) -> Result<(), String> {
        self.0.lock().unwrap().push(mail.clone());
        Ok(())
    }
}

struct World {
    app: axum::Router,
    updates: UpdatesService,
    token: String,
    sent: Arc<Sent>,
    pool: sqlx::PgPool,
}

async fn world(pool: &sqlx::PgPool) -> World {
    let signer = Ed25519Signer::from_pkcs8_base64(&Ed25519Signer::generate().unwrap()).unwrap();
    let admins = Arc::new(PgAdminRepository::new(pool.clone()));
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
    let updates = UpdatesService::new(Arc::new(Store(PgMaintenanceStore::new(pool.clone()))));
    let modules = serde_json::from_value(json!([{
        "name": "quality", "version": "1.0.0",
        "permissions": {
            "labels": { "en": { "owner": "owner" }, "es": { "owner": "responsable" } },
            "actions": [{ "name": "quality:ViewOwnRecords",
                          "description": { "en": "Own, as {{owner}}", "es": "Propia, como {{owner}}" } }],
            "policies": [{ "name": "quality:Owner",
                           "description": { "en": "{{Owner}}", "es": "{{Owner}}" },
                           "actions": ["quality:ViewOwnRecords"] }] } }]))
    .unwrap();
    updates.set_modules(modules).await.unwrap();
    let body: ModuleClientsRequest = serde_json::from_value(json!({ "machine": {
        "capabilities": [], "audiences": ["core"], "secret": SECRET } }))
    .unwrap();
    provider
        .put_module_clients("quality", &body, "https://qd.example.com")
        .await
        .unwrap();
    let sent = Arc::new(Sent::default());
    let resets = PasswordResetService::new(
        admins.clone(),
        Arc::new(PgPasswordResetStore::new(pool.clone())),
        Arc::new(ResetTokenAdapter),
        Arc::new(Argon2Hasher::new(Argon2Params::owasp_default()).unwrap()),
        Arc::new(SystemClock),
        MailSlot::fixed(sent.clone()),
        PasswordPolicy::recommended(),
        Duration::from_secs(30 * 60),
    );
    let app = api::module_v1::routes(api::module_v1::ModuleServices {
        provider: Some(provider.clone()),
        updates: updates.clone(),
        admins: admins.clone(),
        platform: Arc::new(PgPlatformRepository::new(pool.clone())),
        resets,
        audit: Arc::new(PgAuditRepository::new(pool.clone())),
        grantees: Arc::new(application::platform::PlatformGrantees::new(
            admins.clone(),
            application::PlatformService::new(Arc::new(PgPlatformRepository::new(pool.clone()))),
        )),
        link_base: "https://qd.example.com".into(),
    });
    let request = TokenRequest {
        grant_type: Some("client_credentials".into()),
        client_id: Some("quality-machine".into()),
        client_secret: Some(SECRET.into()),
        audience: Some(api::platform_v1::AUDIENCE.into()),
        ..TokenRequest::default()
    };
    let token = provider.token(&request).await.unwrap().access_token;
    World {
        app,
        updates,
        token,
        sent,
        pool: pool.clone(),
    }
}

async fn call(w: &World, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {}", w.token))
        .header("content-type", "application/json")
        // The id of the request the module serves, forwarded.
        .header("x-request-id", "module-request-1")
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
        .unwrap();
    let response = w
        .app
        .clone()
        .layer(axum::middleware::from_fn(api::telemetry::request_context))
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.headers()["x-request-id"], "module-request-1");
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
async fn a_module_invites_mails_and_audits_through_the_core() {
    let db = testkit::spawn_test_db().await;
    let w = world(&db.pool).await;

    let (status, body) = call(&w, "GET", "/v1/platform", None).await;
    assert_eq!(
        (status, body["timezone"].clone()),
        (StatusCode::OK, json!("UTC"))
    );

    // An invitation with the module's own policy; another's is refused.
    let invite = |policy: &str| json!({ "email": "asesor@example.com", "policy": policy });
    let (status, _) = call(
        &w,
        "POST",
        "/v1/accounts/invitations",
        Some(invite("administrator")),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, made) = call(
        &w,
        "POST",
        "/v1/accounts/invitations",
        Some(invite("quality:Owner")),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let id = made["id"].as_str().unwrap().to_string();
    let (status, _) = call(
        &w,
        "POST",
        "/v1/accounts/invitations",
        Some(invite("quality:Owner")),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "the e-mail has an account");
    let (_, listed) = call(&w, "GET", "/v1/accounts", None).await;
    let accounts = listed["accounts"].as_array().unwrap();
    assert!(accounts
        .iter()
        .any(|a| a["id"] == json!(id) && a["pending"] == json!(true)));
    let attached: Vec<String> =
        sqlx::query_scalar("SELECT policy FROM iam_attachments WHERE principal_id = $1::uuid")
            .bind(&id)
            .fetch_all(&w.pool)
            .await
            .unwrap();
    assert_eq!(attached, ["quality:Owner"]);

    // Its activation link, landing on a path of this site only.
    let path = format!("/v1/accounts/{id}/activation");
    let (status, link) = call(&w, "POST", &path, Some(json!({ "next": "/quality/" }))).await;
    assert_eq!(status, StatusCode::OK);
    assert!(link["url"]
        .as_str()
        .unwrap()
        .starts_with("https://qd.example.com/"));
    let (status, _) = call(&w, "POST", &path, Some(json!({ "next": "//evil.example" }))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // An audit entry of the module's own; another's prefix is refused.
    let entry = |action: &str| {
        json!({ "event": "viewed", "subject": id, "action": action,
                "resource": "pipeline/loans", "ip": "192.0.2.1",
                "view": { "purpose": "client_request", "reference": "INC-1",
                          "rows_shown": 2, "fields_shown": ["#1"] } })
    };
    let (status, _) = call(&w, "POST", "/v1/audit", Some(entry("admin:ViewAudit"))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = call(
        &w,
        "POST",
        "/v1/audit",
        Some(entry("quality:ViewPersonalData")),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let recorded: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT request_id FROM admin_audit_events WHERE action = 'quality:ViewPersonalData'",
    )
    .fetch_all(&w.pool)
    .await
    .unwrap();
    assert_eq!(
        recorded,
        [Some("module-request-1".to_string())],
        "one entry, under the module's request id"
    );
}

#[tokio::test]
async fn a_module_mails_accounts_only_plain_or_as_a_notice() {
    let db = testkit::spawn_test_db().await;
    let w = world(&db.pool).await;
    sqlx::query(
        "INSERT INTO admin_users (email, password_hash, role) VALUES ('asesor@example.com', 'x', 'user')",
    )
    .execute(&w.pool)
    .await
    .unwrap();

    // Mail to accounts only.
    let (_, state) = call(&w, "GET", "/v1/mail", None).await;
    assert_eq!(state["configured"], json!(true));
    let mail = |to: &str| json!({ "to": [to], "subject": "Campaña", "text": "Hola" });
    let (status, _) = call(
        &w,
        "POST",
        "/v1/mail",
        Some(mail("someone@elsewhere.example")),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = call(&w, "POST", "/v1/mail", Some(mail("Asesor@example.com"))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let notice = json!({ "to": ["asesor@example.com"], "subject": "Campaña", "notice": {
        "title": "Diciembre", "badge": "Campaña", "paragraphs": ["Uno.", "Dos."],
        "facts": [["Puntaje", "90,0"]], "action": ["Ver", "https://qd.example.com/d"] } });
    let (status, _) = call(&w, "POST", "/v1/mail", Some(notice)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let sent = w.sent.0.lock().unwrap();
    assert_eq!(sent.len(), 2);
    assert!(sent[1]
        .html
        .as_deref()
        .unwrap()
        .contains("https://qd.example.com/d"));
    assert!(sent[1].text.contains("Dos."));
    drop(sent);
}

#[tokio::test]
async fn a_module_asks_its_grantees_and_records_reads_of_silver() {
    let db = testkit::spawn_test_db().await;
    let w = world(&db.pool).await;
    let id: String = sqlx::query_scalar(
        "INSERT INTO admin_users (email, password_hash, role) VALUES ('ana@example.com', 'x', 'user')
         RETURNING id::text",
    )
    .fetch_one(&w.pool)
    .await
    .unwrap();

    // Who may do one of the module's actions, on which resources.
    let ask = |action: &str| json!({ "action": action, "resources": ["pipeline/loans"] });
    let (status, _) = call(&w, "POST", "/v1/iam/grantees", Some(ask("admin:ViewAudit"))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "not the module's");
    let (status, body) = call(
        &w,
        "POST",
        "/v1/iam/grantees",
        Some(ask("quality:ViewOwnRecords")),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["grantees"].is_array());

    // A read of silver, once per query and dataset.
    let read = json!({ "account": id, "reporter": "engine-trino-machine",
        "dataset": "pipeline/loans", "query_id": "q-1", "statement_digest": "ab",
        "rows_shown": 3, "fields_shown": ["email"], "occurred_at": "2026-12-04T10:00:00Z" });
    let (status, first) = call(&w, "POST", "/v1/audit/silver-reads", Some(read.clone())).await;
    assert_eq!(
        (status, first["recorded"].clone()),
        (StatusCode::OK, json!(true))
    );
    let (_, again) = call(&w, "POST", "/v1/audit/silver-reads", Some(read)).await;
    assert_eq!(again["recorded"], json!(false));
}

#[tokio::test]
async fn a_module_names_the_installation_s_words_for_its_permissions_texts() {
    let db = testkit::spawn_test_db().await;
    let w = world(&db.pool).await;
    let texts = |m: &[application::DeclaredModule]| {
        let p = &m[0].permissions;
        (
            p.actions[0].description.clone(),
            p.policies[0].description.clone(),
        )
    };
    let (action, policy) = texts(&w.updates.declared_modules().await.unwrap());
    assert_eq!(action.es, "Propia, como responsable");
    assert_eq!(policy.en, "Owner");

    let (status, _) = call(
        &w,
        "PUT",
        "/v1/labels",
        Some(json!({
        "en": { "owner": "advisor", "other": "x" }, "es": { "owner": "asesor" } })),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (action, policy) = texts(&w.updates.declared_modules().await.unwrap());
    assert_eq!(action.en, "Own, as advisor");
    assert_eq!(action.es, "Propia, como asesor");
    assert_eq!(policy.es, "Asesor");

    let (status, body) = call(
        &w,
        "PUT",
        "/v1/labels",
        Some(json!({
        "en": { "owner": "<b>advisor</b>" } })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (action, _) = texts(&w.updates.declared_modules().await.unwrap());
    assert_eq!(action.en, "Own, as advisor", "kept as it was");
}
