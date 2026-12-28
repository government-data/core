//! `/v1/…` (quality-sdk decisions 0002 and 0015) end to end: a module's
//! machine client, registered as the update agent registers it, gets a
//! token for the core and reads the installed modules; a token for another
//! audience, a person's or none is refused. Needs Docker.

use std::sync::Arc;

use application::UpdatesService;
use auth_gateway::{AuthorizationServer, ModuleClientsRequest, TokenRequest};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use infrastructure::oidc::{Ed25519Signer, PgAuthorizationCodes, PgOidcClients};
use infrastructure::oidc_es256::Es256Signer;
use infrastructure::{
    OAuthSecrets, PgAdminRepository, PgMaintenanceStore, ResetTokenAdapter, SystemClock,
};
use serde_json::{json, Value};
use tower::ServiceExt;

#[path = "../../server/src/updates_wiring.rs"]
mod updates_wiring;
use updates_wiring::Store;

const SECRET: &str = "machine-secret-0123456789abcde";

async fn get(app: &axum::Router, token: Option<&str>) -> (StatusCode, Value) {
    let mut request = Request::builder().uri("/v1/modules");
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn token(provider: &AuthorizationServer, audience: &str) -> String {
    let request = TokenRequest {
        grant_type: Some("client_credentials".into()),
        client_id: Some("orchestrator-machine".into()),
        client_secret: Some(SECRET.into()),
        audience: Some(audience.into()),
        ..TokenRequest::default()
    };
    provider.token(&request).await.unwrap().access_token
}

#[tokio::test]
async fn a_modules_machine_client_reads_the_installed_modules() {
    let db = testkit::spawn_test_db().await;
    let pool = db.pool.clone();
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
    // A token for Trino is signed ES256.
    .with_signer(Arc::new(
        Es256Signer::from_pkcs8_base64(&Es256Signer::generate().unwrap()).unwrap(),
    ));
    let updates = UpdatesService::new(Arc::new(Store(PgMaintenanceStore::new(pool))));
    let modules = serde_json::from_value(json!([
        { "name": "orchestrator", "version": "1.2.0", "provides": ["orchestration"] },
        { "name": "engine-trino", "version": "0.3.0", "drain_path": "/drain" },
    ]))
    .unwrap();
    updates.set_modules(modules).await.unwrap();
    let body: ModuleClientsRequest = serde_json::from_value(json!({ "machine": {
        "capabilities": ["sql-query"], "audiences": ["core", "trino"], "secret": SECRET,
        "requires": ["sql-query"] } }))
    .unwrap();
    provider
        .put_module_clients("orchestrator", &body, "https://qd.example.com")
        .await
        .unwrap();
    let app = api::platform_v1::routes(Some(provider.clone()), updates.clone());

    let core = token(&provider, api::platform_v1::AUDIENCE).await;
    let (status, body) = get(&app, Some(&core)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({ "modules": [
            { "name": "orchestrator", "version": "1.2.0", "provides": ["orchestration"],
              "machine_clients": [{ "id": "orchestrator-machine", "requires": ["sql-query"] }] },
            { "name": "engine-trino", "version": "0.3.0", "provides": [],
              "machine_clients": [] },
        ] })
    );

    let trino = token(&provider, "trino").await;
    for (who, token) in [
        ("another audience", Some(trino.as_str())),
        ("a forged token", Some("at+jwt|x.y.z")),
        ("no token", None),
    ] {
        let (status, body) = get(&app, token).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{who}");
        assert!(body.get("modules").is_none(), "{who}");
    }

    let without = api::platform_v1::routes(None, updates);
    let (status, _) = get(&without, Some(&core)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "no provider");
    drop(db);
}

#[tokio::test]
async fn a_module_reads_which_of_its_actions_a_person_holds() {
    use application::PlatformService;
    use infrastructure::PgPlatformRepository;

    let db = testkit::spawn_test_db().await;
    let pool = db.pool.clone();
    let updates = UpdatesService::new(Arc::new(Store(PgMaintenanceStore::new(pool.clone()))));
    let platform = PlatformService::new(Arc::new(PgPlatformRepository::new(pool.clone())))
        .with_updates(updates.clone());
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
    let action = |name: &str| {
        json!({ "name": name,
        "description": { "en": "Do it", "es": "Hacerlo" } })
    };
    // An action on resources of a kind of its own (decision 0107).
    let on_flows = json!({ "name": "orchestrator:RunWorkflow", "resource": "flow",
        "description": { "en": "Run a flow", "es": "Ejecutar un flujo" } });
    let modules = serde_json::from_value(json!([{
        "name": "orchestrator", "version": "1.2.0",
        "permissions": {
            "actions": [on_flows, action("orchestrator:ViewFlows")],
            "policies": [{ "name": "orchestrator:Viewers",
                           "description": { "en": "Viewers", "es": "Lectores" },
                           "actions": ["orchestrator:ViewFlows"] }] } }]))
    .unwrap();
    updates.set_modules(modules).await.unwrap();
    let body: ModuleClientsRequest = serde_json::from_value(json!({ "machine": {
        "capabilities": ["orchestration"], "audiences": ["core"], "secret": SECRET } }))
    .unwrap();
    provider
        .put_module_clients("orchestrator", &body, "https://qd.example.com")
        .await
        .unwrap();
    let ana: String = sqlx::query_scalar(
        "INSERT INTO admin_users (email, password_hash, role) VALUES ('ana@example.com', 'x', 'user')
         RETURNING id::text",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO iam_attachments (principal_kind, principal_id, policy)
         VALUES ('user', $1::uuid, 'orchestrator:Viewers')",
    )
    .bind(&ana)
    .execute(&pool)
    .await
    .unwrap();
    let root_id = nightly_runs(&platform, &pool, &ana).await;
    platform.invalidate_permissions();
    let app = api::platform_v1::routes(Some(provider.clone()), updates);
    let core = token(&provider, api::platform_v1::AUDIENCE).await;

    let path = format!("/v1/iam/effective?subject={ana}");
    let (status, body) = get_path(&app, &path, Some(&core)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["subject"], json!(ana));
    assert_eq!(
        body["actions"],
        json!(["orchestrator:RunWorkflow", "orchestrator:ViewFlows"])
    );
    assert_eq!(body["everything"], json!(false));
    // Its statements, narrowed to the module's actions, resources as they
    // are: the module checks a flow by itself.
    let statements: Vec<iam::Statement> =
        serde_json::from_value(body["statements"].clone()).unwrap();
    let held = iam::Permissions::from_statements(statements);
    assert!(held.can("orchestrator:RunWorkflow", "flow/nightly-loans"));
    assert!(!held.can("orchestrator:RunWorkflow", "flow/nightly-prod"));
    assert!(!held.can("orchestrator:RunWorkflow", "flow/weekly"));
    assert!(held.can("orchestrator:ViewFlows", "*"));

    let (_, root_body) = get_path(
        &app,
        &format!("/v1/iam/effective?subject={root_id}"),
        Some(&core),
    )
    .await;
    assert_eq!(root_body["everything"], json!(true));

    let nobody = "/v1/iam/effective?subject=00000000-0000-0000-0000-000000000000";
    let (status, _) = get_path(&app, nobody, Some(&core)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = get_path(&app, &path, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    drop(db);
}

/// A custom policy on the module's flows, attached to `ana`: the nightly
/// ones but production's. Returns an administrator's id.
async fn nightly_runs(
    platform: &application::PlatformService,
    pool: &sqlx::PgPool,
    ana: &str,
) -> String {
    let root_id: String = sqlx::query_scalar(
        "INSERT INTO admin_users (email, password_hash, role) VALUES ('root@example.com', 'x', 'admin')
         RETURNING id::text",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let root = platform
        .actor(&root_id, &domain::Role::admin(), None)
        .await
        .unwrap();
    let nightly = vec![
        iam::Statement::allow(&["orchestrator:RunWorkflow"], &["flow/nightly-*"]),
        iam::Statement {
            effect: iam::Effect::Deny,
            ..iam::Statement::allow(&["orchestrator:*"], &["flow/nightly-prod"])
        },
    ];
    platform
        .put_policy(&root, "nightly-runs", "", nightly)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO iam_attachments (principal_kind, principal_id, policy)
         VALUES ('user', $1::uuid, 'nightly-runs')",
    )
    .bind(ana)
    .execute(pool)
    .await
    .unwrap();
    root_id
}

async fn get_path(app: &axum::Router, path: &str, token: Option<&str>) -> (StatusCode, Value) {
    let mut request = Request::builder().uri(path);
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// The orchestrator (provides `orchestration`), quality (requires it, with
/// `quality:ViewSources` on sources) and a lake module (requires nothing).
async fn relying_modules(provider: &AuthorizationServer, updates: &UpdatesService) {
    let action = |name: &str, kind: Option<&str>| {
        json!({ "name": name, "resource": kind,
                "description": { "en": "Do it", "es": "Hacerlo" } })
    };
    let modules = serde_json::from_value(json!([
        { "name": "orchestrator", "version": "1.2.0", "provides": ["orchestration"],
          "permissions": { "actions": [action("orchestrator:ViewFlows", None)] } },
        { "name": "quality", "version": "1.4.0",
          "permissions": { "actions": [action("quality:ViewSources", Some("source"))] } },
        { "name": "lake", "version": "0.8.0",
          "permissions": { "actions": [action("lake:Read", None)] } },
    ]))
    .unwrap();
    updates.set_modules(modules).await.unwrap();
    for (module, requires) in [
        ("orchestrator", json!([])),
        ("quality", json!(["sql-query", "orchestration"])),
        ("lake", json!([])),
    ] {
        let body: ModuleClientsRequest = serde_json::from_value(json!({ "machine": {
            "capabilities": [], "audiences": ["core"], "secret": SECRET,
            "requires": requires } }))
        .unwrap();
        provider
            .put_module_clients(module, &body, "https://qd.example.com")
            .await
            .unwrap();
    }
}

/// Quality decision 0118: the orchestrator shows a module's process only to
/// whoever holds the module's action on it, so it asks for that module's
/// action too (`also`). Only a module that requires a capability the caller
/// provides may be checked so; anything else is left out.
#[tokio::test]
async fn a_module_checks_the_actions_of_a_module_that_relies_on_it() {
    use application::PlatformService;
    use infrastructure::PgPlatformRepository;

    let db = testkit::spawn_test_db().await;
    let pool = db.pool.clone();
    let updates = UpdatesService::new(Arc::new(Store(PgMaintenanceStore::new(pool.clone()))));
    let platform = PlatformService::new(Arc::new(PgPlatformRepository::new(pool.clone())))
        .with_updates(updates.clone());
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
    relying_modules(&provider, &updates).await;
    let ana: String = sqlx::query_scalar(
        "INSERT INTO admin_users (email, password_hash, role) VALUES ('ana@example.com', 'x', 'user')
         RETURNING id::text",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let root_id: String = sqlx::query_scalar(
        "INSERT INTO admin_users (email, password_hash, role) VALUES ('root@example.com', 'x', 'admin')
         RETURNING id::text",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let root = platform
        .actor(&root_id, &domain::Role::admin(), None)
        .await
        .unwrap();
    let statements = vec![
        iam::Statement::allow(&["orchestrator:ViewFlows"], &["*"]),
        iam::Statement::allow(&["quality:ViewSources"], &["source/s1"]),
        iam::Statement::allow(&["lake:Read"], &["*"]),
        iam::Statement::allow(&["admin:ManageUsers"], &["*"]),
    ];
    platform
        .put_policy(&root, "source-s1", "", statements)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO iam_attachments (principal_kind, principal_id, policy)
         VALUES ('user', $1::uuid, 'source-s1')",
    )
    .bind(&ana)
    .execute(&pool)
    .await
    .unwrap();
    platform.invalidate_permissions();
    let app = api::platform_v1::routes(Some(provider.clone()), updates);
    let core = token(&provider, api::platform_v1::AUDIENCE).await;

    let path = format!(
        "/v1/iam/effective?subject={ana}&also=quality:ViewSources,lake:Read,quality:Nothing"
    );
    let (status, body) = get_path(&app, &path, Some(&core)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["also"], json!(["quality:ViewSources"]), "{body}");
    assert_eq!(
        body["actions"],
        json!(["orchestrator:ViewFlows", "quality:ViewSources"])
    );
    let statements: Vec<iam::Statement> =
        serde_json::from_value(body["statements"].clone()).unwrap();
    let held = iam::Permissions::from_statements(statements);
    assert!(held.can("quality:ViewSources", "source/s1"));
    assert!(!held.can("quality:ViewSources", "source/s2"));
    assert!(
        !held.can("lake:Read", "x"),
        "lake relies on no capability of ours"
    );

    // The core's own actions: any module may ask whether a person holds one.
    let core_action =
        format!("/v1/iam/effective?subject={ana}&also=admin:ManageUsers,admin:ViewAudit");
    let (status, body) = get_path(&app, &core_action, Some(&core)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["also"],
        json!(["admin:ManageUsers", "admin:ViewAudit"]),
        "{body}"
    );
    assert_eq!(
        body["actions"],
        json!(["orchestrator:ViewFlows", "admin:ManageUsers"])
    );

    let plain = format!("/v1/iam/effective?subject={ana}");
    let (_, body) = get_path(&app, &plain, Some(&core)).await;
    assert_eq!(body["actions"], json!(["orchestrator:ViewFlows"]));
    assert_eq!(body["also"], json!([]));
    drop(db);
}
