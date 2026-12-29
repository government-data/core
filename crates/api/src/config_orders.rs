//! Settings → Entity configuration (decision 0114): the orders a person
//! gives the update agent, which takes them at its next round
//! ([`crate::updater_v1_config_orders`]).
//!
//! | Route | Does | Needs |
//! | --- | --- | --- |
//! | `GET /configuration/orders` | the orders, newest first (no archive, no password) | `admin:LoadConfiguration` or `admin:Configure` |
//! | `POST /configuration/orders/upload` | a release (`{name, archive: base64, sums}`) to be loaded in stages | `admin:LoadConfiguration` |
//! | `POST /configuration/orders/seed` | the applied release's seed, its passwords typed in the page | `admin:LoadConfiguration` |
//!
//! `admin:LoadConfiguration` is allowed only by its exact name: no
//! wildcard, not the `admin` role. Behind the session middleware (CSRF on
//! changes). Each order is audited (`resource_created`, the action, the
//! order's kind and name); the archive and the passwords are held in memory
//! until the agent takes them, never written and never logged.

use std::time::SystemTime;

use application::{NewConfigOrder, PlatformService, SeedOptions, SeedPasswords};
use auth_gateway::AuditService;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use domain::{AdminId, AuditEventType, NewActionAudit};
use iam::catalog::LOAD_CONFIGURATION;
use iam::Actor;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::ClientIp;
use crate::error::ApiError;
use crate::platform::{actor, to_api};
use crate::session::CurrentSession;

type ApiResult<T> = Result<T, ApiError>;

/// An upload's body: the archive in base64 (a third more than its 32 MiB).
const UPLOAD_LIMIT: usize = application::CONFIG_ORDER_MAX_ARCHIVE / 3 * 4 + 256 * 1024;

#[derive(Clone)]
struct Orders {
    platform: PlatformService,
    audit: AuditService,
}

/// The routes, to merge under the session middleware.
pub fn routes(platform: PlatformService, audit: AuditService) -> Router {
    Router::new()
        .route("/configuration/orders", get(list))
        .route(
            "/configuration/orders/upload",
            post(upload).layer(DefaultBodyLimit::max(UPLOAD_LIMIT)),
        )
        .route("/configuration/orders/seed", post(seed))
        .with_state(Orders { platform, audit })
}

fn view(o: &application::ConfigOrderView) -> Value {
    json!({
        "id": o.id,
        "kind": o.kind,
        "by": o.by,
        "at": o.at,
        "state": o.state.name(),
        "name": o.name,
        "seed": o.seed.as_ref().map(|s| json!({
            "server": s.server, "port": s.port, "sql_user": s.sql_user, "reader": s.reader,
            "source": s.source, "until": s.until, "dry_run": s.dry_run,
        })),
        "version": o.version,
        "detail": o.detail,
        "lines": o.lines,
        "taken_at": o.taken_at,
        "done_at": o.done_at,
    })
}

async fn list(
    State(s): State<Orders>,
    Extension(session): Extension<CurrentSession>,
) -> ApiResult<([(header::HeaderName, &'static str); 1], Json<Value>)> {
    let actor = actor(&s.platform, &session).await?;
    let orders = s.platform.config_orders(&actor).map_err(to_api)?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "orders": orders.iter().map(view).collect::<Vec<_>>(),
            "may_load": actor.may(LOAD_CONFIGURATION),
        })),
    ))
}

async fn audited(s: &Orders, by: &Actor, resource: String, ip: String, headers: &HeaderMap) {
    let event = NewActionAudit {
        event_type: AuditEventType::ResourceCreated,
        admin_id: Some(AdminId::new(by.admin_id.clone())),
        service_account: by.service_account.clone(),
        job_id: None,
        action: LOAD_CONFIGURATION.to_string(),
        resource,
        ip,
        user_agent: headers
            .get(header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.chars().take(512).collect()),
        occurred_at: SystemTime::now(),
    };
    if let Err(e) = s.audit.record_action(&event).await {
        tracing::warn!("configuration orders: audit not recorded: {e}");
    }
}

#[derive(Deserialize)]
struct UploadBody {
    name: String,
    archive: String,
    sums: String,
}

async fn upload(
    State(s): State<Orders>,
    Extension(session): Extension<CurrentSession>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(body): Json<UploadBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let actor = actor(&s.platform, &session).await?;
    let order = NewConfigOrder::upload_base64(body.name.clone(), &body.archive, body.sums)
        .ok_or_else(|| {
            ApiError::bad_request("invalid", texts::tr!("api.configuration.archiveUnreadable"))
        })?;
    let v = s
        .platform
        .queue_config_order(&actor, order)
        .map_err(to_api)?;
    let resource = format!("configuration/order/{}/upload/{}", v.id, body.name);
    audited(&s, &actor, resource, ip, &headers).await;
    Ok((StatusCode::ACCEPTED, Json(view(&v))))
}

#[derive(Deserialize)]
struct SeedBody {
    server: String,
    #[serde(default)]
    port: Option<u16>,
    #[serde(default)]
    sql_user: Option<String>,
    #[serde(default)]
    reader: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    until: Option<u32>,
    #[serde(default)]
    dry_run: bool,
    sql_password: String,
    reader_password: String,
}

async fn seed(
    State(s): State<Orders>,
    Extension(session): Extension<CurrentSession>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(body): Json<SeedBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let actor = actor(&s.platform, &session).await?;
    let blank = |v: Option<String>| v.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let options = SeedOptions {
        server: body.server.trim().to_string(),
        port: body.port,
        sql_user: blank(body.sql_user),
        reader: blank(body.reader),
        source: blank(body.source),
        until: body.until,
        dry_run: body.dry_run,
    };
    let source = options.source.clone().unwrap_or_else(|| "*".into());
    let order = NewConfigOrder::Seed {
        options,
        passwords: SeedPasswords {
            sql_password: body.sql_password,
            reader_password: body.reader_password,
        },
    };
    let v = s
        .platform
        .queue_config_order(&actor, order)
        .map_err(to_api)?;
    let resource = format!("configuration/order/{}/seed/{source}", v.id);
    audited(&s, &actor, resource, ip, &headers).await;
    Ok((StatusCode::ACCEPTED, Json(view(&v))))
}
