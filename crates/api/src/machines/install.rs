//! What a new machine is installed with (decision 0029; 0066 step 11; R3
//! of 2026-11-29), on the public entry point and without a session:
//!
//! | Route                  | For                                 |
//! | ---------------------- | ----------------------------------- |
//! | `GET /install/join.sh` | anyone: the command checks its hash |
//! | `GET /install/ca.crt`  | anyone: the script checks its hash  |
//! | `GET /install/qd-node` | anyone: the script checks its hash  |
//! | `GET /install/lake-drbd` | anyone: the script checks its hash |
//! | `GET /install/lake-kit/{file}` | anyone: checked against `SHA256SUMS`, whose hash the script names |
//!
//! A role's files and values come from the module that declares it, once
//! the machine is approved, never from here.

use application::{JoinCommand, MachinesService};
use auth_gateway::InstallFile;
use axum::extract::State;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use serde::Serialize;
use utoipa::ToSchema;

use super::no_ca;
use crate::error::ApiError;

/// The install routes' state: the use cases.
#[derive(Debug, Clone)]
pub struct InstallState {
    machines: MachinesService,
}

/// Mount the install routes.
pub fn routes(machines: MachinesService) -> Router {
    Router::new()
        .route("/install/join.sh", get(join_script_handler))
        .route("/install/ca.crt", get(install_ca_handler))
        .route("/install/qd-node", get(node_agent_handler))
        .route("/install/lake-drbd", get(install_lake_tool_handler))
        .route("/install/lake-kit/{file}", get(lake_kit_handler))
        .with_state(InstallState { machines })
}

/// The command Settings shows to add the machine, with every hash in it.
#[derive(Debug, Serialize, ToSchema)]
pub struct JoinCommandOut {
    /// Where the command downloads `join.sh` from.
    script_url: String,
    /// The SHA-256 of `join.sh`, which the command checks before running it.
    script_sha256: String,
    /// The CA's SHA-256 (of its DER), which the script checks: `--ca-sha256`.
    ca_sha256: String,
    /// The command to run on the new server, as root; it holds the token.
    command: String,
}

impl From<JoinCommand> for JoinCommandOut {
    fn from(c: JoinCommand) -> Self {
        Self {
            script_url: c.script_url,
            script_sha256: c.script_sha256,
            ca_sha256: c.ca_sha256,
            command: c.command,
        }
    }
}

/// `GET /install/join.sh`: the script the join command runs once its
/// SHA-256 is checked.
#[utoipa::path(
    get,
    path = "/install/join.sh",
    responses(
        (status = 200, description = "join.sh; its SHA-256 in X-Content-SHA256", body = String, content_type = "text/plain"),
        (status = 503, description = "This API serves no installation files"),
    ),
    tag = "machines",
)]
pub async fn join_script_handler(State(state): State<InstallState>) -> Response {
    match state.machines.join_script() {
        Some(script) => served(script, "text/x-shellscript; charset=utf-8"),
        None => unavailable(),
    }
}

/// `GET /install/qd-node`: the node agent `join.sh` installs once its
/// SHA-256, which the script names, is checked (R3 of 2026-11-29).
#[utoipa::path(
    get,
    path = "/install/qd-node",
    responses(
        (status = 200, description = "The node agent's binary; its SHA-256 in X-Content-SHA256", body = Vec<u8>, content_type = "application/octet-stream"),
        (status = 503, description = "This API serves no node agent"),
    ),
    tag = "machines",
)]
pub async fn node_agent_handler(State(state): State<InstallState>) -> Response {
    let Some(node) = state.machines.node_binary() else {
        return unavailable();
    };
    let mut response = (
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        node.bytes.as_ref().clone(),
    )
        .into_response();
    if let Ok(sha) = HeaderValue::from_str(&node.sha256) {
        response.headers_mut().insert("x-content-sha256", sha);
    }
    response
}

/// `GET /install/lake-drbd`: the lake's DRBD tool (core decision 0109)
/// `join.sh` installs on a lake machine once its SHA-256, which the script
/// names, is checked.
#[utoipa::path(
    get,
    path = "/install/lake-drbd",
    responses(
        (status = 200, description = "qd-lake-drbd; its SHA-256 in X-Content-SHA256", body = String, content_type = "text/x-shellscript"),
        (status = 503, description = "This API serves no lake DRBD tool"),
    ),
    tag = "machines",
)]
pub async fn install_lake_tool_handler(State(state): State<InstallState>) -> Response {
    match state.machines.lake_tool() {
        Some(tool) => binary(tool, "text/x-shellscript; charset=utf-8"),
        None => unavailable(),
    }
}

/// `GET /install/lake-kit/{file}`: one file of the lake's DRBD kit (its
/// debs and `SHA256SUMS`), which `join.sh` checks against `SHA256SUMS`,
/// itself checked against the hash the script names.
#[utoipa::path(
    get,
    path = "/install/lake-kit/{file}",
    params(("file" = String, Path, description = "`SHA256SUMS` or one of the debs it names")),
    responses(
        (status = 200, description = "The file", body = Vec<u8>, content_type = "application/octet-stream"),
        (status = 404, description = "No such file in the kit"),
    ),
    tag = "machines",
)]
pub async fn lake_kit_handler(
    State(state): State<InstallState>,
    axum::extract::Path(file): axum::extract::Path<String>,
) -> Response {
    match state.machines.lake_kit_file(&file) {
        Some(f) => binary(f, "application/octet-stream"),
        None => (StatusCode::NOT_FOUND, "no such file in the lake kit").into_response(),
    }
}

fn binary(file: application::NodeBinary, content_type: &'static str) -> Response {
    let mut response = (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        file.bytes.as_ref().clone(),
    )
        .into_response();
    if let Ok(sha) = HeaderValue::from_str(&file.sha256) {
        response.headers_mut().insert("x-content-sha256", sha);
    }
    response
}

/// `GET /install/ca.crt`: the installation's CA, which `join.sh` checks
/// against `--ca-sha256` before it sends the token anywhere.
#[utoipa::path(
    get,
    path = "/install/ca.crt",
    responses(
        (status = 200, description = "The CA, PEM; its SHA-256 (of its DER) in X-Content-SHA256", body = String, content_type = "application/x-pem-file"),
        (status = 503, description = "The installation has no CA"),
    ),
    tag = "machines",
)]
pub async fn install_ca_handler(State(state): State<InstallState>) -> Response {
    match state.machines.install_ca() {
        Some(ca) => served(ca, "application/x-pem-file"),
        None => no_ca(),
    }
}

/// A file with its SHA-256, which a cache must check again.
fn served(file: InstallFile, content_type: &'static str) -> Response {
    let cache = "no-cache";
    let mut response = (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, cache),
        ],
        file.body,
    )
        .into_response();
    if let Ok(sha) = HeaderValue::from_str(&file.sha256) {
        response.headers_mut().insert("x-content-sha256", sha);
    }
    response
}

fn unavailable() -> Response {
    let message = texts::tr!("api.machines.installUnavailable");
    ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "no_install", message).into_response()
}
