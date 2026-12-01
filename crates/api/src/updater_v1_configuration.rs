//! `updater/v1`'s calls for an entity's configuration release (quality-sdk
//! decision 0024, core decision 0096), for the update agent's certificate
//! alone, as the rest of [`crate::updater_v1`]:
//!
//! | Call | Does |
//! | --- | --- |
//! | `PUT /updater/v1/configuration/{version}` | the release checked whole, landed on an empty `main` or as a draft (`dry_run`: checked only) |
//! | `GET /updater/v1/configuration` | the releases and their states, the last compile check of `main` |
//! | `PUT /updater/v1/configuration/{version}/dashboards` | what the dashboards' module imported |
//!
//! The catalog is the quality module's, behind [`ConfigurationReleases`]
//! (the server's). Every step is recorded in the audit chain with the
//! agent's machine as the actor: versions, tags, commits, SHA-256s, the
//! operator's login name and reason classes; never a file's text. No body
//! is logged.

use std::sync::Arc;

use application::MachinesService;
use auth_gateway::http::client_cert::ClientCertificates;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Extension, Json, Router};
use domain::AuditEventType;
use serde_json::Value;

use crate::auth::ClientIp;
use crate::updater_v1::{refusal, require_updater, unavailable, Caller, Gate};

/// The largest release taken: a package's 16 MiB of files, as JSON.
const BODY_LIMIT: usize = 24 * 1024 * 1024;

/// The catalog's side of the calls, as JSON in and out.
#[async_trait::async_trait]
pub trait ConfigurationReleases: Send + Sync {
    /// The release; its answer has `state` (`applied`, `pending_approval`,
    /// `refused`, `checked`, …). `Err`: the catalog or the store failed.
    async fn receive(&self, version: &str, body: Value) -> Result<Value, String>;
    async fn overview(&self) -> Result<Value, String>;
    /// `false` if no release has that version and SHA-256.
    async fn dashboards(&self, version: &str, body: Value) -> Result<bool, String>;
}

#[derive(Clone)]
struct Releases(Arc<dyn ConfigurationReleases>);

/// Mount the calls.
pub fn routes(
    releases: Arc<dyn ConfigurationReleases>,
    machines: MachinesService,
    certificates: ClientCertificates,
) -> Router {
    Router::new()
        .route(
            "/updater/v1/configuration/{version}",
            put(receive).layer(DefaultBodyLimit::max(BODY_LIMIT)),
        )
        .route("/updater/v1/configuration", get(overview))
        .route(
            "/updater/v1/configuration/{version}/dashboards",
            put(dashboards),
        )
        .with_state(Releases(releases))
        .layer(axum::middleware::from_fn_with_state(
            Gate::new(machines, certificates),
            require_updater,
        ))
}

/// One event of the audit chain; a failure to record is logged.
async fn record(
    caller: &Caller,
    event: AuditEventType,
    detail: String,
    ip: String,
    headers: &HeaderMap,
) {
    let origin = crate::machines::origin(ip, headers);
    let recorded = caller
        .machines
        .module_event(event, &caller.machine, "configuration", detail, &origin)
        .await;
    if let Err(e) = recorded {
        tracing::warn!("updater/v1 configuration: the audit could not be recorded: {e:?}");
    }
}

/// A field of the body as text, for the audit (at most 200 characters).
fn field(body: &Value, name: &str) -> String {
    body[name]
        .as_str()
        .unwrap_or_default()
        .chars()
        .take(200)
        .collect()
}

/// `PUT /updater/v1/configuration/{version}`.
async fn receive(
    State(Releases(releases)): State<Releases>,
    Extension(caller): Extension<Caller>,
    Path(version): Path<String>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Ok(body) = serde_json::from_slice::<Value>(&body) else {
        return refusal(StatusCode::BAD_REQUEST, "not a configuration release");
    };
    let dry_run = body["dry_run"].as_bool().unwrap_or(false);
    let received = format!(
        "version:{} tag:{} commit:{} sha256:{} repository:{} operator:{}",
        version.chars().take(64).collect::<String>(),
        field(&body, "source_tag"),
        field(&body, "source_commit"),
        field(&body, "sha256"),
        field(&body, "repository"),
        field(&body, "operator"),
    );
    let answer = match releases.receive(&version, body).await {
        Ok(answer) => answer,
        Err(e) => {
            tracing::error!(error = %e, "updater/v1 configuration");
            return unavailable();
        }
    };
    if !dry_run {
        record(
            &caller,
            AuditEventType::ConfigurationReceived,
            received,
            ip.clone(),
            &headers,
        )
        .await;
        let state = answer["state"].as_str().unwrap_or_default();
        let (event, detail) = if state == "refused" {
            let class = answer["reason"].as_str().unwrap_or_default();
            (
                AuditEventType::ConfigurationRefused,
                format!("version:{version} reason:{class}"),
            )
        } else {
            let main = answer["main_commit"].as_str().unwrap_or("-");
            let conflicts = answer["conflicts"].as_array().map_or(0, Vec::len);
            let detail =
                format!("version:{version} state:{state} main:{main} conflicts:{conflicts}");
            (AuditEventType::ConfigurationLanded, detail)
        };
        record(&caller, event, detail, ip, &headers).await;
    }
    Json(answer).into_response()
}

/// `GET /updater/v1/configuration`.
async fn overview(State(Releases(releases)): State<Releases>) -> Response {
    match releases.overview().await {
        Ok(v) => Json(v).into_response(),
        Err(e) => {
            tracing::error!(error = %e, "updater/v1 configuration");
            unavailable()
        }
    }
}

/// `PUT /updater/v1/configuration/{version}/dashboards`: `204`.
async fn dashboards(
    State(Releases(releases)): State<Releases>,
    Extension(caller): Extension<Caller>,
    Path(version): Path<String>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let module = field(&body, "module");
    let count = body["uuids"].as_array().map_or(0, Vec::len);
    let outcome = field(&body, "outcome");
    match releases.dashboards(&version, body).await {
        Ok(true) => {
            let detail =
                format!("version:{version} outcome:{outcome} module:{module} count:{count}");
            record(
                &caller,
                AuditEventType::ConfigurationDashboards,
                detail,
                ip,
                &headers,
            )
            .await;
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => refusal(StatusCode::NOT_FOUND, "no such configuration release"),
        Err(e) => {
            tracing::error!(error = %e, "updater/v1 configuration");
            unavailable()
        }
    }
}
