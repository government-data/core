//! The lake as a module reaches it through the core (decision 0107), on an
//! ephemeral PostgreSQL for the module's machine client and a lake in
//! memory: the catalog's namespaces and tables, and objects under the
//! module's own name only, each written once. Needs Docker.

use std::sync::Arc;

use application::lake::WAREHOUSE;
use auth_gateway::{AuthorizationServer, ModuleClientsRequest, TokenRequest};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use infrastructure::oidc::{Ed25519Signer, PgAuthorizationCodes, PgOidcClients};
use infrastructure::{OAuthSecrets, PgAdminRepository, ResetTokenAdapter, SystemClock};
use serde_json::{json, Value};
use testkit::lake::InMemoryLake;
use tower::ServiceExt;

const SECRET: &str = "machine-secret-0123456789abcde";

async fn token(pool: &sqlx::PgPool) -> (AuthorizationServer, String) {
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
    );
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
    (provider, token)
}

async fn call(
    app: &axum::Router,
    token: &str,
    method: &str,
    path: &str,
    body: &[u8],
) -> (StatusCode, Vec<u8>) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"));
    if !body.is_empty() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(Body::from(body.to_vec())).unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, bytes.to_vec())
}

fn json_of(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap_or(Value::Null)
}

#[tokio::test]
async fn a_module_reads_the_catalog_and_keeps_its_own_objects() {
    let db = testkit::spawn_test_db().await;
    let (provider, token) = token(&db.pool).await;
    let lake = Arc::new(InMemoryLake::default());
    lake.state
        .lock()
        .unwrap()
        .warehouses
        .insert(WAREHOUSE.into(), Default::default());
    lake.add_table(WAREHOUSE, "loans_silver", "loans");
    let app = api::lake_v1::routes(Some(provider.clone()), Some(lake.clone()), None, None);

    let own = "/v1/lake/namespaces/loans_silver/tables";
    let (status, body) = call(&app, &token, "GET", own, b"").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json_of(&body)["tables"], json!(["loans"]));
    let (status, body) = call(
        &app,
        &token,
        "GET",
        "/v1/lake/namespaces/loans_silver/tables/loans",
        b"",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(json_of(&body)["location"].is_string());
    let (status, _) = call(
        &app,
        &token,
        "GET",
        "/v1/lake/namespaces/loans_silver/tables/gone",
        b"",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(&app, &token, "PUT", "/v1/lake/namespaces/loans_gold", b"").await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // Its own objects, each written once.
    let key = "/v1/lake/objects/quality/manifests/loans/2026-10-31/extract/1.json";
    let (status, _) = call(&app, &token, "PUT", key, b"{\"rows\":3}").await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _) = call(&app, &token, "PUT", key, b"{\"rows\":9}").await;
    assert_eq!(status, StatusCode::OK, "already there");
    let (status, body) = call(&app, &token, "GET", key, b"").await;
    assert_eq!(
        (status, body.as_slice()),
        (StatusCode::OK, b"{\"rows\":3}".as_slice())
    );
    for other in [
        "/v1/lake/objects/manifests/loans/x.json",
        "/v1/lake/objects/orchestrator/x.json",
        "/v1/lake/objects/quality/../orchestrator/x.json",
        "/v1/lake/objects/quality",
    ] {
        let (status, _) = call(&app, &token, "GET", other, b"").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{other}");
    }

    let (status, _) = call(
        &app,
        &token,
        "DELETE",
        "/v1/lake/namespaces/loans_silver/tables/loans",
        b"",
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let without = api::lake_v1::routes(Some(provider), None, None, None);
    let (status, _) = call(&without, &token, "GET", "/v1/lake/namespaces", b"").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn a_module_gets_credentials_to_write_under_its_own_prefix_only() {
    let db = testkit::spawn_test_db().await;
    let (provider, token) = token(&db.pool).await;
    let lake = Arc::new(InMemoryLake::default());
    lake.state
        .lock()
        .unwrap()
        .warehouses
        .insert(WAREHOUSE.into(), Default::default());
    let app = api::lake_v1::routes(Some(provider), Some(lake), None, None);
    let ask = |prefix: &str| {
        Request::builder()
            .method("POST")
            .uri("/v1/lake/credentials")
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .body(Body::from(json!({ "write_under": prefix }).to_string()))
            .unwrap()
    };
    let response = app.clone().oneshot(ask("quality/landing/")).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let v = json_of(&body);
    for field in ["access_key", "secret_key", "session_token", "expires_at"] {
        assert!(v[field].as_str().is_some_and(|s| !s.is_empty()), "{field}");
    }
    assert_eq!(v["bucket"], json!(WAREHOUSE));
    assert_eq!(v["endpoint"], json!("https://lake.test"));
    for other in ["orchestrator/landing/", "landing/", "quality/../x/"] {
        let response = app.clone().oneshot(ask(other)).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{other}");
    }
    // Deleting under its own prefix (a files source emptied), and only there.
    let ask_delete = |prefix: &str| {
        Request::builder()
            .method("POST")
            .uri("/v1/lake/credentials")
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .body(Body::from(
                json!({ "write_under": prefix, "delete": true }).to_string(),
            ))
            .unwrap()
    };
    let response = app
        .clone()
        .oneshot(ask_delete("quality/landing/entregas/"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let response = app
        .clone()
        .oneshot(ask_delete("orchestrator/landing/"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

/// Data buckets (quality decision 0114, amendment of 2026-12-22): a claim
/// on a bucket not marked is kept as a request and refused; once an
/// administrator marks it the claim holds, and read keys come only under
/// the claimed prefix of a marked bucket.
#[tokio::test]
async fn a_module_reads_a_data_bucket_only_once_marked_and_under_its_claim() {
    let db = testkit::spawn_test_db().await;
    let (provider, token) = token(&db.pool).await;
    let lake = Arc::new(InMemoryLake::default());
    lake.state
        .lock()
        .unwrap()
        .warehouses
        .insert(WAREHOUSE.into(), Default::default());
    // The fake lake issues keys only for buckets it knows.
    lake.state
        .lock()
        .unwrap()
        .warehouses
        .insert("files".into(), Default::default());
    let data = Arc::new(infrastructure::PgLakeDataBuckets::new(db.pool.clone()));
    let app = api::lake_v1::routes(Some(provider), Some(lake), None, Some(data));
    let claim = json!({ "bucket": "files", "prefix": "entregas/" }).to_string();
    let path = "/v1/lake/data-claims/source/entregas";

    let (status, body) = call(&app, &token, "PUT", path, claim.as_bytes()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(json_of(&body)["error"], json!("not_a_data_bucket"));
    let kept: i64 =
        sqlx::query_scalar("SELECT count(*) FROM lake_data_bucket_claims WHERE bucket = 'files'")
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(kept, 1, "the claim is kept as a request");
    let creds = |prefix: &str| json!({ "bucket": "files", "prefix": prefix }).to_string();
    let (status, _) = call(
        &app,
        &token,
        "POST",
        "/v1/lake/data-credentials",
        creds("entregas/").as_bytes(),
    )
    .await;
    assert_ne!(status, StatusCode::OK, "no keys to a bucket not marked");

    // An internal bucket is never claimed.
    let internal = json!({ "bucket": "qd-lake", "prefix": "" }).to_string();
    let (status, _) = call(&app, &token, "PUT", path, internal.as_bytes()).await;
    assert_ne!(status, StatusCode::NO_CONTENT);

    sqlx::query(
        "INSERT INTO lake_data_buckets (bucket, marked_by) \
         VALUES ('files', '00000000-0000-0000-0000-0000000000a1')",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    let (status, _) = call(&app, &token, "PUT", path, claim.as_bytes()).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = call(&app, &token, "GET", "/v1/lake/data-buckets", b"").await;
    assert_eq!(status, StatusCode::OK);
    assert!(json_of(&body).to_string().contains("files"));
    let (status, body) = call(
        &app,
        &token,
        "POST",
        "/v1/lake/data-credentials",
        creds("entregas/2026/").as_bytes(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json_of(&body)["bucket"], json!("files"));
    let (status, _) = call(
        &app,
        &token,
        "POST",
        "/v1/lake/data-credentials",
        creds("otros/").as_bytes(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "outside its claim");

    let (status, _) = call(&app, &token, "DELETE", path, b"").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = call(&app, &token, "DELETE", path, b"").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// A machine token of a module other than quality (superset).
async fn another_modules_token(provider: &AuthorizationServer) -> String {
    let body: ModuleClientsRequest = serde_json::from_value(json!({ "machine": {
        "capabilities": [], "audiences": ["core"], "secret": SECRET } }))
    .unwrap();
    provider
        .put_module_clients("superset", &body, "https://qd.example.com")
        .await
        .unwrap();
    provider
        .token(&TokenRequest {
            grant_type: Some("client_credentials".into()),
            client_id: Some("superset-machine".into()),
            client_secret: Some(SECRET.into()),
            audience: Some(api::platform_v1::AUDIENCE.into()),
            ..TokenRequest::default()
        })
        .await
        .unwrap()
        .access_token
}

#[tokio::test]
async fn only_the_quality_module_lists_the_layers_buckets_and_gets_their_keys() {
    let db = testkit::spawn_test_db().await;
    let (provider, token) = token(&db.pool).await;
    let other = another_modules_token(&provider).await;
    let lake = Arc::new(InMemoryLake::default());
    for w in [WAREHOUSE, "datos-a"] {
        lake.state
            .lock()
            .unwrap()
            .warehouses
            .insert(w.into(), Default::default());
    }
    lake.add_table("datos-a", "loans_silver", "loans");
    let sealer = infrastructure::SecretBox::from_key(&[3; 32]).unwrap();
    let layers = Arc::new(infrastructure::PgLakeLayers::new(db.pool.clone(), sealer));
    let data = Arc::new(infrastructure::PgLakeDataBuckets::new(db.pool.clone()));
    let app = api::lake_v1::routes_with_layers(
        Some(provider),
        Some(lake),
        None,
        Some(data),
        Some(layers.clone()),
    );

    let (status, body) = call(&app, &token, "GET", "/v1/lake/layers", b"").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json_of(&body), json!({ "buckets": [] }));
    let keys = "/v1/lake/layers/datos-a/engine-keys";
    let (status, body) = call(&app, &token, "POST", keys, b"").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(json_of(&body)["error"], json!("not_a_layers_bucket"));
    let tables = "/v1/lake/namespaces/loans_silver/tables?warehouse=datos-a";
    let (status, _) = call(&app, &token, "GET", tables, b"").await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "not a layers bucket yet"
    );

    let admin = domain::AdminId::new("00000000-0000-0000-0000-0000000000a1");
    use auth_gateway::{LakeLayersStore, LayersMarked};
    let at = std::time::SystemTime::now();
    assert_eq!(
        layers.mark("datos-a", &admin, at).await.unwrap(),
        LayersMarked::NotMarked,
        "only a data bucket"
    );
    sqlx::query(
        "INSERT INTO lake_data_buckets (bucket, marked_by) \
         VALUES ('datos-a', '00000000-0000-0000-0000-0000000000a1')",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    assert_eq!(
        layers.mark("datos-a", &admin, at).await.unwrap(),
        LayersMarked::Marked
    );
    assert_eq!(
        layers.mark("datos-a", &admin, at).await.unwrap(),
        LayersMarked::Already
    );
    let sealed: String = sqlx::query_scalar(
        "SELECT engine_secret_key FROM lake_data_buckets WHERE bucket = 'datos-a'",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();

    let (status, body) = call(&app, &token, "GET", "/v1/lake/layers", b"").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json_of(&body),
        json!({ "buckets": [{ "bucket": "datos-a", "revision": 1 }] })
    );
    let (status, body) = call(&app, &token, "POST", keys, b"").await;
    assert_eq!(status, StatusCode::OK);
    let given = json_of(&body);
    assert_eq!(given["revision"], json!(1));
    let secret = given["secret_key"].as_str().unwrap();
    assert_eq!(secret.len(), 40);
    assert!(!sealed.contains(secret), "the secret is sealed at rest");
    let (status, body) = call(&app, &token, "GET", tables, b"").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json_of(&body), json!({ "tables": ["loans"] }));
    let own = "/v1/lake/namespaces/loans_silver/tables";
    let (status, body) = call(&app, &token, "GET", own, b"").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json_of(&body),
        json!({ "tables": [] }),
        "the warehouse's own"
    );

    for path in ["/v1/lake/layers", tables] {
        let (status, _) = call(&app, &other, "GET", path, b"").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
    }
    let (status, _) = call(&app, &other, "POST", keys, b"").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_layers_bucket_s_namespace_goes_with_its_views_never_a_table() {
    let db = testkit::spawn_test_db().await;
    let (provider, token) = token(&db.pool).await;
    let other = another_modules_token(&provider).await;
    let lake = Arc::new(InMemoryLake::default());
    for w in [WAREHOUSE, "datos-a"] {
        lake.state
            .lock()
            .unwrap()
            .warehouses
            .insert(w.into(), Default::default());
    }
    let sealer = infrastructure::SecretBox::from_key(&[3; 32]).unwrap();
    let layers = Arc::new(infrastructure::PgLakeLayers::new(db.pool.clone(), sealer));
    let data = Arc::new(infrastructure::PgLakeDataBuckets::new(db.pool.clone()));
    sqlx::query(
        "INSERT INTO lake_data_buckets (bucket, marked_by) \
         VALUES ('datos-a', '00000000-0000-0000-0000-0000000000a1')",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    let admin = domain::AdminId::new("00000000-0000-0000-0000-0000000000a1");
    use auth_gateway::LakeLayersStore;
    layers
        .mark("datos-a", &admin, std::time::SystemTime::now())
        .await
        .unwrap();
    let app = api::lake_v1::routes_with_layers(
        Some(provider),
        Some(lake.clone()),
        None,
        Some(data),
        Some(layers),
    );

    // A retired bucket's gold: its views keep the namespace once its
    // tables are gone; the namespace is dropped with them, never a table.
    lake.add_table("datos-a", "quality_gold", "rule_results");
    lake.state
        .lock()
        .unwrap()
        .views
        .entry(("datos-a".into(), "quality_gold".into()))
        .or_default()
        .extend(["v_rule_results".to_string(), "current_run".to_string()]);
    let gold = "/v1/lake/namespaces/quality_gold?warehouse=datos-a";
    let (status, _) = call(&app, &other, "DELETE", gold, b"").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "the layers module only");
    let (status, body) = call(&app, &token, "DELETE", gold, b"").await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "a table is never dropped here"
    );
    assert_eq!(json_of(&body)["error"], json!("namespace_has_tables"));
    let table = "/v1/lake/namespaces/quality_gold/tables/rule_results?warehouse=datos-a";
    let (status, _) = call(&app, &token, "DELETE", table, b"").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(
        lake.snapshot()
            .tables
            .contains_key(&("datos-a".into(), "quality_gold".into())),
        "the views keep the namespace"
    );
    let (status, _) = call(&app, &token, "DELETE", gold, b"").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let left = lake.snapshot();
    assert!(!left
        .tables
        .keys()
        .any(|(w, n)| w == "datos-a" && n == "quality_gold"));
    assert!(left.views.is_empty());
    let (status, _) = call(&app, &token, "DELETE", gold, b"").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    for warehouse in ["", "?warehouse=qd-lake"] {
        let path = format!("/v1/lake/namespaces/loans_silver{warehouse}");
        let (status, body) = call(&app, &token, "DELETE", &path, b"").await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{path}");
        assert_eq!(json_of(&body)["error"], json!("not_a_layers_bucket"));
    }
    let unmarked = "/v1/lake/namespaces/quality_gold?warehouse=datos-z";
    let (status, _) = call(&app, &token, "DELETE", unmarked, b"").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}
