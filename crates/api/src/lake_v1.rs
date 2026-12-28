//! The lake as a module reaches it through the core (decision 0107): the
//! core holds the lake's issuer and its admin adapter (0078, 0091), so a
//! module's catalog reads and objects go through its machine client, in the
//! installation's warehouse ([`application::lake::WAREHOUSE`]).
//!
//! | Call | Does |
//! | ---- | ---- |
//! | `GET /v1/lake/namespaces` | `{namespaces}` |
//! | `PUT /v1/lake/namespaces/{namespace}` | makes it unless it is there |
//! | `GET /v1/lake/namespaces/{namespace}/tables` | `{tables}` |
//! | `GET /v1/lake/namespaces/{namespace}/tables/{table}` | `{location, columns: [[name, type]], rows?, updated_behind_ms?}`, `404` if none; `rows`, its current snapshot's `total-records` (0 with none, `null` when it does not say), `updated_behind_ms`, how far its metadata's `last-updated-ms` is before its newest snapshot or metadata log entry (Iceberg refuses it past a minute: a machine's clock behind wrote it), both from its metadata as the catalog serves it, when the lake reads it |
//! | `DELETE /v1/lake/namespaces/{namespace}/tables/{table}` | drops it with its files; `404` if none |
//! | `DELETE /v1/lake/namespaces/{namespace}?warehouse=<bucket>` | drops a layers bucket's namespace with its views (a retired bucket's gold, so the bucket may be unmarked): `204`, `404` if none, `409 namespace_has_tables` while it holds a table (never dropped here); the layers module only, never in the installation's warehouse (`422 not_a_layers_bucket`) |
//! | `PUT /v1/lake/objects/{*key}` | writes the body unless an object is there: `201`, or `200` |
//! | `GET /v1/lake/objects/{*key}` | the object, `404` if none |
//! | `POST /v1/lake/credentials` `{write_under, delete?}` | short-lived credentials that read the warehouse and write objects under `write_under` (the module's own prefix; with `delete`, also delete them there), with where to use them: `{access_key, secret_key, session_token, expires_at, bucket, endpoint, region, path_style}` (quality decision 0114: files landed and converted; too large for this route's bodies) |
//! | `GET /v1/lake/data-buckets` | `{buckets}`: the data buckets' names (quality decision 0114, amendment of 2026-12-22: a files source's location) |
//! | `PUT /v1/lake/data-claims/{*holder}` `{bucket, prefix}` | the module reads `bucket` under `prefix` for `holder` (its own name for it, e.g. `source/<name>`): `204`; `422 not_a_data_bucket` when the bucket is not marked yet (the claim kept as a request, pending in Settings → Lake) |
//! | `DELETE /v1/lake/data-claims/{*holder}` | the claim released: `204`, `404` if none |
//! | `POST /v1/lake/data-credentials` `{bucket, prefix}` | short-lived credentials that only read and list `bucket` under `prefix`, when one of the module's claims covers it (`403 not_claimed` otherwise): the same shape as `/v1/lake/credentials` |
//! | `GET /v1/lake/layers` | `{buckets: [{bucket, revision}]}`: the layers buckets (quality decision 0114, layers per bucket) and each one's query-engine key revision; the layers module only |
//! | `POST /v1/lake/layers/{bucket}/engine-keys` | `{access_key, secret_key, revision}`: that bucket's query-engine key, for the catalogs gold's install makes; the layers module only, never logged |
//! | `?warehouse=<bucket>` on the namespaces' and tables' routes | in that layers bucket's table catalog instead of the warehouse; the layers module only |
//! | `GET /v1/lake/move` | `{state, writes_paused}`: the lake's move into pools (core decision 0110); while `writes_paused`, a module starts no work that writes the lake |
//!
//! An object's key starts with the calling module's name
//! (`quality/manifests/…`): a module reads and writes its own objects only.
//! Without a lake every call is a `503`.

use std::sync::Arc;

use application::lake::{Lake, LakeError, LakeGrant, UrlStyle, WriteOnce, WAREHOUSE};
use auth_gateway::AuthorizationServer;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use serde_json::json;

use crate::platform_v1::{require_module_client, ModuleCaller};
use crate::updater_v1::refusal;

/// The largest object a module writes (a run's manifest is a few KiB).
const MAX_OBJECT: usize = 8 * 1024 * 1024;

/// The module whose datasets' layers may live in layers buckets (quality
/// decision 0114, layers per bucket): only it lists them, gets their keys
/// and reaches their table catalogs.
pub const LAYERS_MODULE: &str = "quality";

#[derive(Clone)]
struct LakeState {
    provider: Option<AuthorizationServer>,
    lake: Option<Arc<dyn Lake>>,
    moves: Option<Arc<dyn auth_gateway::LakeMoves>>,
    data: Option<Arc<dyn auth_gateway::LakeDataBuckets>>,
    layers: Option<Arc<dyn auth_gateway::LakeLayersStore>>,
}

/// Mount the routes; `lake` is `None` until the installation has one;
/// `moves`, the lake's moves into pools; `data`, the data buckets and
/// the modules' claims on them.
pub fn routes(
    provider: Option<AuthorizationServer>,
    lake: Option<Arc<dyn Lake>>,
    moves: Option<Arc<dyn auth_gateway::LakeMoves>>,
    data: Option<Arc<dyn auth_gateway::LakeDataBuckets>>,
) -> Router {
    routes_with_layers(provider, lake, moves, data, None)
}

/// [`routes`] with the layers buckets' store.
pub fn routes_with_layers(
    provider: Option<AuthorizationServer>,
    lake: Option<Arc<dyn Lake>>,
    moves: Option<Arc<dyn auth_gateway::LakeMoves>>,
    data: Option<Arc<dyn auth_gateway::LakeDataBuckets>>,
    layers: Option<Arc<dyn auth_gateway::LakeLayersStore>>,
) -> Router {
    let state = LakeState {
        provider: provider.clone(),
        lake,
        moves,
        data,
        layers,
    };
    Router::new()
        .route("/v1/lake/move", get(lake_move))
        .route("/v1/lake/namespaces", get(namespaces))
        .route(
            "/v1/lake/namespaces/{namespace}",
            put(ensure_namespace).delete(drop_namespace),
        )
        .route("/v1/lake/namespaces/{namespace}/tables", get(tables))
        .route(
            "/v1/lake/namespaces/{namespace}/tables/{table}",
            get(table).delete(drop_table),
        )
        .route(
            "/v1/lake/objects/{*key}",
            get(read_object).put(write_object),
        )
        .route("/v1/lake/credentials", post(credentials))
        .route("/v1/lake/data-buckets", get(data_buckets))
        .route("/v1/lake/data-claims/{*holder}", put(claim).delete(release))
        .route("/v1/lake/data-credentials", post(data_credentials))
        .route("/v1/lake/layers", get(layers_buckets))
        .route("/v1/lake/layers/{bucket}/engine-keys", post(engine_keys))
        .layer(axum::extract::DefaultBodyLimit::max(MAX_OBJECT))
        .with_state(state)
        .layer(axum::middleware::from_fn_with_state(
            provider,
            require_module_client,
        ))
}

fn lake_of(s: &LakeState) -> Result<&Arc<dyn Lake>, Box<Response>> {
    s.lake.as_ref().ok_or_else(|| {
        Box::new(refusal(
            StatusCode::SERVICE_UNAVAILABLE,
            "the installation has no lake",
        ))
    })
}

fn failed(what: &str, e: LakeError) -> Response {
    match e {
        LakeError::Invalid(why) => refusal(StatusCode::UNPROCESSABLE_ENTITY, why),
        LakeError::Conflict(why) => refusal(StatusCode::CONFLICT, why),
        other => {
            tracing::warn!("v1 lake {what}: {other:?}");
            refusal(StatusCode::SERVICE_UNAVAILABLE, "the lake did not answer")
        }
    }
}

/// A name of the catalog: letters, digits, `_` and `-`.
fn name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 128
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

macro_rules! lake {
    ($s:expr) => {
        match lake_of(&$s) {
            Ok(l) => l,
            Err(r) => return *r,
        }
    };
}

/// The lake's move into pools as a module needs it: whether its writes
/// pause now (the move's last moment, or a pool leaving: a minute or so).
async fn lake_move(State(s): State<LakeState>) -> Response {
    let latest = match &s.moves {
        Some(moves) => moves.latest().await,
        None => Ok(None),
    };
    let paused = match &s.moves {
        Some(moves) => moves.writes_paused().await,
        None => Ok(false),
    };
    match latest.and_then(|m| paused.map(|p| (m, p))) {
        Ok((m, paused)) => {
            let state = m.as_ref().map(|m| m.state.as_str());
            Json(json!({ "state": state, "writes_paused": paused })).into_response()
        }
        Err(e) => {
            tracing::warn!("v1 lake move: {e}");
            refusal(StatusCode::SERVICE_UNAVAILABLE, "the lake's move not read")
        }
    }
}

/// `?warehouse=`: a layers bucket's table catalog instead of the
/// warehouse's.
#[derive(Debug, Default, serde::Deserialize)]
struct InWarehouse {
    warehouse: Option<String>,
}

/// The warehouse a catalog call is in: the installation's, or the layers
/// bucket `?warehouse=` names, for the layers module only.
async fn warehouse_of(
    s: &LakeState,
    caller: &ModuleCaller,
    asked: &InWarehouse,
) -> Result<String, Box<Response>> {
    let bucket = match asked.warehouse.as_deref() {
        None | Some(WAREHOUSE) => return Ok(WAREHOUSE.to_string()),
        Some(b) => b,
    };
    layers_module(s, caller).await?;
    let store = layers_of(s)?;
    match store.keys(bucket).await {
        Ok(Some(_)) => Ok(bucket.to_string()),
        Ok(None) => Err(Box::new(not_a_layers_bucket())),
        Err(e) => Err(Box::new(stored("layers buckets", e))),
    }
}

async fn namespaces(
    State(s): State<LakeState>,
    Extension(caller): Extension<ModuleCaller>,
    Query(asked): Query<InWarehouse>,
) -> Response {
    let warehouse = match warehouse_of(&s, &caller, &asked).await {
        Ok(w) => w,
        Err(r) => return *r,
    };
    match lake!(s).namespaces(&warehouse).await {
        Ok(names) => Json(json!({ "namespaces": names })).into_response(),
        Err(e) => failed("namespaces", e),
    }
}

async fn ensure_namespace(
    State(s): State<LakeState>,
    Extension(caller): Extension<ModuleCaller>,
    Query(asked): Query<InWarehouse>,
    Path(ns): Path<String>,
) -> Response {
    if !name(&ns) {
        return refusal(StatusCode::UNPROCESSABLE_ENTITY, "not a namespace's name");
    }
    let warehouse = match warehouse_of(&s, &caller, &asked).await {
        Ok(w) => w,
        Err(r) => return *r,
    };
    match lake!(s).ensure_namespace(&warehouse, &ns).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => failed("namespace", e),
    }
}

/// A layers bucket's namespace dropped with its views, never a table: the
/// views of a retired bucket's gold keep its namespace, and a bucket with a
/// namespace is never unmarked (quality decision 0114, layers per bucket).
async fn drop_namespace(
    State(s): State<LakeState>,
    Extension(caller): Extension<ModuleCaller>,
    Query(asked): Query<InWarehouse>,
    Path(ns): Path<String>,
) -> Response {
    if !name(&ns) {
        return refusal(StatusCode::UNPROCESSABLE_ENTITY, "not a namespace's name");
    }
    // Only in a layers bucket: the installation's warehouse is never
    // emptied through here, whoever asks.
    if matches!(asked.warehouse.as_deref(), None | Some(WAREHOUSE)) {
        return not_a_layers_bucket();
    }
    let warehouse = match warehouse_of(&s, &caller, &asked).await {
        Ok(w) => w,
        Err(r) => return *r,
    };
    match lake!(s).drop_namespace(&warehouse, &ns).await {
        Ok(true) => {
            tracing::info!(bucket = %warehouse, namespace = %ns,
                "a layers bucket's namespace dropped with its views");
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(LakeError::Conflict(_)) => (
            StatusCode::CONFLICT,
            Json(json!({ "error": "namespace_has_tables",
                         "message": "the namespace holds tables: drop them first" })),
        )
            .into_response(),
        Err(e) => failed("drop namespace", e),
    }
}

async fn tables(
    State(s): State<LakeState>,
    Extension(caller): Extension<ModuleCaller>,
    Query(asked): Query<InWarehouse>,
    Path(ns): Path<String>,
) -> Response {
    let warehouse = match warehouse_of(&s, &caller, &asked).await {
        Ok(w) => w,
        Err(r) => return *r,
    };
    match lake!(s).tables(&warehouse, &ns).await {
        Ok(tables) => Json(json!({ "tables": tables })).into_response(),
        Err(e) => failed("tables", e),
    }
}

async fn table(
    State(s): State<LakeState>,
    Extension(caller): Extension<ModuleCaller>,
    Query(asked): Query<InWarehouse>,
    Path((ns, t)): Path<(String, String)>,
) -> Response {
    let warehouse = match warehouse_of(&s, &caller, &asked).await {
        Ok(w) => w,
        Err(r) => return *r,
    };
    let lake = lake!(s);
    let location = match lake.table_location(&warehouse, &ns, &t).await {
        Ok(Some(at)) => at,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return failed("table", e),
    };
    let columns = match lake.table_columns(&warehouse, &ns, &t).await {
        Ok(columns) => columns,
        Err(e) => return failed("columns", e),
    };
    let mut answer = json!({
        "location": location,
        "columns": columns.unwrap_or_default(),
    });
    // What its metadata says of its rows and its clock, when this lake
    // reads it: a table Trino refuses still answers here.
    match lake.table_facts(&warehouse, &ns, &t).await {
        Ok(Some(facts)) => {
            answer["rows"] = json!(facts.rows);
            answer["updated_behind_ms"] = json!(facts.updated_behind_ms);
        }
        Ok(None) => {}
        Err(e) => tracing::debug!(error = ?e, "lake_v1: a table's metadata facts"),
    }
    Json(answer).into_response()
}

async fn drop_table(
    State(s): State<LakeState>,
    Extension(caller): Extension<ModuleCaller>,
    Query(asked): Query<InWarehouse>,
    Path((ns, t)): Path<(String, String)>,
) -> Response {
    let warehouse = match warehouse_of(&s, &caller, &asked).await {
        Ok(w) => w,
        Err(r) => return *r,
    };
    match lake!(s).drop_table(&warehouse, &ns, &t).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(e) => failed("drop", e),
    }
}

/// The key, if the calling module may use it: under its own name, no
/// `..`, no empty part.
async fn own_key(s: &LakeState, caller: &ModuleCaller, key: &str) -> Result<(), Box<Response>> {
    let Some(provider) = &s.provider else {
        return Err(Box::new(crate::updater_v1::unavailable()));
    };
    let Some(module) = provider.client_module(&caller.client).await else {
        return Err(Box::new(refusal(
            StatusCode::FORBIDDEN,
            texts::tr!("api.platform.notAModule"),
        )));
    };
    let parts: Vec<&str> = key.split('/').collect();
    let ok = parts.len() > 1
        && parts[0] == module
        && parts
            .iter()
            .all(|p| !p.is_empty() && *p != "." && *p != "..");
    if ok {
        Ok(())
    } else {
        Err(Box::new(refusal(
            StatusCode::FORBIDDEN,
            "an object's key starts with the module's name",
        )))
    }
}

async fn write_object(
    State(s): State<LakeState>,
    Extension(caller): Extension<ModuleCaller>,
    Path(key): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(r) = own_key(&s, &caller, &key).await {
        return *r;
    }
    match lake!(s).write_once(WAREHOUSE, &key, &body).await {
        Ok(WriteOnce::Written) => StatusCode::CREATED.into_response(),
        Ok(WriteOnce::AlreadyThere) => StatusCode::OK.into_response(),
        Err(e) => failed("object", e),
    }
}

async fn read_object(
    State(s): State<LakeState>,
    Extension(caller): Extension<ModuleCaller>,
    Path(key): Path<String>,
) -> Response {
    if let Err(r) = own_key(&s, &caller, &key).await {
        return *r;
    }
    match lake!(s).read_object(WAREHOUSE, &key).await {
        Ok(Some(bytes)) => bytes.into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(e) => failed("object", e),
    }
}

/// How long a module's object credentials last (the lake raises a shorter
/// one to its minimum).
const CREDENTIALS_FOR: std::time::Duration = std::time::Duration::from_secs(3600);

/// What a module asks credentials for.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CredentialsAsked {
    /// The prefix objects are written under: the module's name first
    /// (`quality/landing/`), no `..`.
    write_under: String,
    /// Whether objects under that prefix may also be deleted (quality
    /// decision 0114: a deleted files source's objects emptied).
    #[serde(default)]
    delete: bool,
}

/// Credentials to read the warehouse and write objects once each under
/// the module's own prefix, for files too large for `PUT /v1/lake/objects`
/// (a landed file is up to 2 GiB). Logged by module and prefix, never a
/// key; the module records each issue in the audit log before it asks.
async fn credentials(
    State(s): State<LakeState>,
    Extension(caller): Extension<ModuleCaller>,
    Json(asked): Json<CredentialsAsked>,
) -> Response {
    let prefix = format!("{}/", asked.write_under.trim_end_matches('/'));
    if let Err(r) = own_key(&s, &caller, &format!("{prefix}x")).await {
        return *r;
    }
    let lake = lake!(s);
    let grant = LakeGrant {
        write_objects_under: Some(prefix.clone()),
        delete_objects_under: asked.delete.then(|| prefix.clone()),
        ..LakeGrant::read_only(WAREHOUSE)
    };
    if grant.check().is_err() {
        return refusal(
            StatusCode::UNPROCESSABLE_ENTITY,
            "not a prefix of the warehouse",
        );
    }
    let session = caller
        .client
        .replace(|c: char| !c.is_ascii_alphanumeric(), "-");
    let issued = lake.credentials(&grant, &session, CREDENTIALS_FOR).await;
    let endpoint = lake.object_endpoint().await;
    match issued.and_then(|c| endpoint.map(|e| (c, e))) {
        Ok((c, endpoint)) => {
            tracing::info!(client = %caller.client, prefix = %prefix, delete = asked.delete, "v1 lake credentials issued");
            let expires_at: chrono::DateTime<chrono::Utc> = c.expires_at.into();
            let p = lake.properties();
            Json(json!({
                "access_key": c.access_key,
                "secret_key": c.secret_key,
                "session_token": c.session_token,
                "expires_at": expires_at.to_rfc3339(),
                "bucket": WAREHOUSE,
                "endpoint": endpoint,
                "region": p.region,
                "path_style": p.url_style == UrlStyle::Path,
            }))
            .into_response()
        }
        Err(e) => failed("credentials", e),
    }
}

fn data_of(s: &LakeState) -> Result<&Arc<dyn auth_gateway::LakeDataBuckets>, Box<Response>> {
    s.data.as_ref().ok_or_else(|| {
        Box::new(refusal(
            StatusCode::SERVICE_UNAVAILABLE,
            "the installation keeps no data buckets",
        ))
    })
}

/// The calling module's name, as its machine client says.
async fn module_of(s: &LakeState, caller: &ModuleCaller) -> Result<String, Box<Response>> {
    let Some(provider) = &s.provider else {
        return Err(Box::new(crate::updater_v1::unavailable()));
    };
    provider.client_module(&caller.client).await.ok_or_else(|| {
        Box::new(refusal(
            StatusCode::FORBIDDEN,
            texts::tr!("api.platform.notAModule"),
        ))
    })
}

fn stored(what: &str, e: domain::RepositoryError) -> Response {
    tracing::warn!("v1 lake {what}: {e}");
    refusal(
        StatusCode::SERVICE_UNAVAILABLE,
        "the data buckets were not read",
    )
}

fn layers_of(s: &LakeState) -> Result<&Arc<dyn auth_gateway::LakeLayersStore>, Box<Response>> {
    s.layers.as_ref().ok_or_else(|| {
        Box::new(refusal(
            StatusCode::SERVICE_UNAVAILABLE,
            "the installation has no layers buckets",
        ))
    })
}

/// Refuses every module but [`LAYERS_MODULE`].
async fn layers_module(s: &LakeState, caller: &ModuleCaller) -> Result<(), Box<Response>> {
    let module = module_of(s, caller).await?;
    if module == LAYERS_MODULE {
        Ok(())
    } else {
        Err(Box::new(refusal(
            StatusCode::FORBIDDEN,
            "only the quality module reaches the layers buckets",
        )))
    }
}

fn not_a_layers_bucket() -> Response {
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        Json(json!({ "error": "not_a_layers_bucket",
                     "message": "not a data bucket marked for layers (Settings → Lake)" })),
    )
        .into_response()
}

/// The layers buckets and their keys' revisions.
async fn layers_buckets(
    State(s): State<LakeState>,
    Extension(caller): Extension<ModuleCaller>,
) -> Response {
    if let Err(r) = layers_module(&s, &caller).await {
        return *r;
    }
    let store = match layers_of(&s) {
        Ok(l) => l,
        Err(r) => return *r,
    };
    match store.layers().await {
        Ok(layers) => {
            let buckets: Vec<_> = layers
                .into_iter()
                .filter(|l| auth_gateway::may_hold_layers(&l.bucket))
                .map(|l| json!({ "bucket": l.bucket, "revision": l.revision }))
                .collect();
            Json(json!({ "buckets": buckets })).into_response()
        }
        Err(e) => stored("layers buckets", e),
    }
}

/// A layers bucket's query-engine key, for gold's install.
async fn engine_keys(
    State(s): State<LakeState>,
    Extension(caller): Extension<ModuleCaller>,
    Path(bucket): Path<String>,
) -> Response {
    if let Err(r) = layers_module(&s, &caller).await {
        return *r;
    }
    let store = match layers_of(&s) {
        Ok(l) => l,
        Err(r) => return *r,
    };
    match store.keys(&bucket).await {
        Ok(Some((keys, revision))) => {
            tracing::info!(client = %caller.client, bucket, revision,
                "v1 lake layers bucket's engine key given");
            Json(json!({
                "access_key": keys.access_key,
                "secret_key": keys.secret_key,
                "revision": revision,
            }))
            .into_response()
        }
        Ok(None) => not_a_layers_bucket(),
        Err(e) => stored("layers buckets", e),
    }
}

/// The data buckets' names, for a module's form (a files source's
/// location): never an internal bucket.
async fn data_buckets(State(s): State<LakeState>) -> Response {
    let data = match data_of(&s) {
        Ok(d) => d,
        Err(r) => return *r,
    };
    match data.marked().await {
        Ok(marked) => {
            let names: Vec<String> = marked
                .into_iter()
                .map(|m| m.bucket)
                .filter(|b| auth_gateway::may_be_data_bucket(b))
                .collect();
            Json(json!({ "buckets": names })).into_response()
        }
        Err(e) => stored("data buckets", e),
    }
}

/// What a module claims of a data bucket, or asks to read.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct DataPlace {
    bucket: String,
    /// Empty: the whole bucket; else folders, each ending in `/`.
    #[serde(default)]
    prefix: String,
}

fn valid_holder(h: &str) -> bool {
    (1..=200).contains(&h.len())
        && h.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'-'))
        && !h.split('/').any(|p| p.is_empty() || p == "." || p == "..")
}

fn not_a_data_bucket() -> Response {
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        Json(json!({ "error": "not_a_data_bucket",
                     "message": "not a data bucket of the lake (Settings → Lake)" })),
    )
        .into_response()
}

/// The module reads `bucket` under `prefix` for `holder` from now on (its
/// earlier claim for that holder replaced): only a data bucket.
async fn claim(
    State(s): State<LakeState>,
    Extension(caller): Extension<ModuleCaller>,
    Path(holder): Path<String>,
    Json(place): Json<DataPlace>,
) -> Response {
    let data = match data_of(&s) {
        Ok(d) => d,
        Err(r) => return *r,
    };
    let module = match module_of(&s, &caller).await {
        Ok(m) => m,
        Err(r) => return *r,
    };
    if !valid_holder(&holder) || !auth_gateway::valid_prefix(&place.prefix) {
        return refusal(
            StatusCode::UNPROCESSABLE_ENTITY,
            "not a holder's name or not a prefix (folders, each ending in /)",
        );
    }
    if !auth_gateway::may_be_data_bucket(&place.bucket) {
        return not_a_data_bucket();
    }
    let at = std::time::SystemTime::now();
    match data
        .claim(&module, &holder, &place.bucket, &place.prefix, at)
        .await
    {
        Ok(auth_gateway::Claimed::Claimed) => {
            tracing::info!(
                module,
                holder,
                bucket = place.bucket,
                prefix = place.prefix,
                "v1 lake: a data bucket claimed"
            );
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(auth_gateway::Claimed::NotMarked) => {
            tracing::info!(
                module,
                holder,
                bucket = place.bucket,
                "v1 lake: a bucket asked for, not a data bucket yet (pending in Settings → Lake)"
            );
            not_a_data_bucket()
        }
        Err(e) => stored("claim", e),
    }
}

/// The module's claim for `holder` released.
async fn release(
    State(s): State<LakeState>,
    Extension(caller): Extension<ModuleCaller>,
    Path(holder): Path<String>,
) -> Response {
    let data = match data_of(&s) {
        Ok(d) => d,
        Err(r) => return *r,
    };
    let module = match module_of(&s, &caller).await {
        Ok(m) => m,
        Err(r) => return *r,
    };
    match data.release(&module, &holder).await {
        Ok(true) => {
            tracing::info!(module, holder, "v1 lake: a data bucket's claim released");
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(e) => stored("release", e),
    }
}

/// Credentials that only read and list a data bucket under a prefix one
/// of the calling module's claims covers. Logged by module, bucket and
/// prefix, never a key.
async fn data_credentials(
    State(s): State<LakeState>,
    Extension(caller): Extension<ModuleCaller>,
    Json(place): Json<DataPlace>,
) -> Response {
    let data = match data_of(&s) {
        Ok(d) => d,
        Err(r) => return *r,
    };
    let module = match module_of(&s, &caller).await {
        Ok(m) => m,
        Err(r) => return *r,
    };
    if !auth_gateway::may_be_data_bucket(&place.bucket)
        || !auth_gateway::valid_prefix(&place.prefix)
    {
        return not_a_data_bucket();
    }
    match data.marked().await {
        Ok(marked) if marked.iter().any(|m| m.bucket == place.bucket) => {}
        Ok(_) => return not_a_data_bucket(),
        Err(e) => return stored("data buckets", e),
    }
    let claims = match data.claims(Some(&place.bucket)).await {
        Ok(c) => c,
        Err(e) => return stored("claims", e),
    };
    let covered = claims
        .iter()
        .any(|c| c.module == module && auth_gateway::covers(&c.prefix, &place.prefix));
    if !covered {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "not_claimed",
                         "message": "the module claims no such data bucket and prefix" })),
        )
            .into_response();
    }
    let lake = lake!(s);
    let grant = LakeGrant::read_under(&place.bucket, &place.prefix);
    if grant.check().is_err() {
        return not_a_data_bucket();
    }
    let session = caller
        .client
        .replace(|c: char| !c.is_ascii_alphanumeric(), "-");
    let issued = lake.credentials(&grant, &session, CREDENTIALS_FOR).await;
    let endpoint = lake.object_endpoint().await;
    match issued.and_then(|c| endpoint.map(|e| (c, e))) {
        Ok((c, endpoint)) => {
            tracing::info!(client = %caller.client, module, bucket = %place.bucket,
                prefix = %place.prefix, "v1 lake data credentials issued");
            let expires_at: chrono::DateTime<chrono::Utc> = c.expires_at.into();
            let p = lake.properties();
            Json(json!({
                "access_key": c.access_key,
                "secret_key": c.secret_key,
                "session_token": c.session_token,
                "expires_at": expires_at.to_rfc3339(),
                "bucket": place.bucket,
                "endpoint": endpoint,
                "region": p.region,
                "path_style": p.url_style == UrlStyle::Path,
            }))
            .into_response()
        }
        Err(e) => failed("data credentials", e),
    }
}
