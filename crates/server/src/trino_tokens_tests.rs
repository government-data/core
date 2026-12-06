//! A module's jobs' Trino tokens on an ephemeral PostgreSQL: a client that
//! consumes `sql-query` gets a job's token, signed ES256 by the own client;
//! one that does not, or a subject that is not a job's, gets none. Needs
//! Docker.

use std::sync::Arc;

use auth_gateway::{AuthorizationServer, ModuleClientsRequest, TokenRequest};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use base64::Engine;
use infrastructure::oidc::{Ed25519Signer, PgAuthorizationCodes, PgOidcClients};
use infrastructure::oidc_es256::Es256Signer;
use infrastructure::{OAuthSecrets, PgAdminRepository, ResetTokenAdapter, SystemClock};
use serde_json::{json, Value};
use tower::ServiceExt;

const SECRET: &str = "machine-secret-0123456789abcde";
const JOB: &str = "0b3a1c2e-1111-4222-8333-444455556666";

async fn module_token(provider: &AuthorizationServer, module: &str, consumes: &[&str]) -> String {
    let body: ModuleClientsRequest = serde_json::from_value(json!({ "machine": {
        "capabilities": consumes, "audiences": ["core"], "secret": SECRET } }))
    .unwrap();
    provider
        .put_module_clients(module, &body, "https://qd.example.com")
        .await
        .unwrap();
    let request = TokenRequest {
        grant_type: Some("client_credentials".into()),
        client_id: Some(format!("{module}-machine")),
        client_secret: Some(SECRET.into()),
        audience: Some(api::platform_v1::AUDIENCE.into()),
        ..TokenRequest::default()
    };
    provider.token(&request).await.unwrap().access_token
}

async fn ask(app: &axum::Router, token: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("POST")
        .uri("/v1/tokens/trino")
        .header("authorization", format!("Bearer {token}"))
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

fn claims(token: &str) -> Value {
    let payload = token.split('.').nth(1).unwrap();
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .unwrap();
    serde_json::from_slice(&raw).unwrap()
}

#[tokio::test]
async fn a_module_that_consumes_sql_query_gets_its_jobs_tokens() {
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
    .with_signer(Arc::new(
        Es256Signer::from_pkcs8_base64(&Es256Signer::generate().unwrap()).unwrap(),
    ));
    let app = super::routes(Some(provider.clone()), &pool);
    let quality = module_token(&provider, "quality", &["sql-query"]).await;
    let docs = module_token(&provider, "docs", &[]).await;

    let job = json!({ "job": JOB, "user": "rules", "dataset": "loans", "actor": "engine-trino" });
    let (status, body) = ask(&app, &quality, job.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let token = body["access_token"].as_str().unwrap();
    let c = claims(token);
    assert_eq!(c["aud"], json!("trino"));
    assert!(c["sub"].as_str().unwrap().contains(JOB), "{c}");

    let (status, _) = ask(&app, &docs, job).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "no sql-query");
    let not_a_job = json!({ "job": "x", "user": "rules", "dataset": "loans", "actor": "w" });
    let (status, _) = ask(&app, &quality, not_a_job).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = ask(
        &app,
        &quality,
        json!({ "job": JOB, "user": "root", "actor": "w" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}
