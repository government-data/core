//! `PUT /internal/machines/role-backups/{module}/{id}` (quality-sdk
//! decision 0020, point 3): an approved machine reports its dump of a role
//! backup its registry answer asked for, with its certificate on Traefik's
//! internal entry point, as it asks for the registry. The body is
//! `{"state": "checked", "volumes": [{"volume", "bytes", "sha256"}]}` or
//! `{"state": "failed", "error": "…"}`; `204` when taken, `404` for a
//! request no longer held (an old id) or not of its role. Names, sizes and
//! digests only: no data, no path.

use application::{DumpedVolume, MachinesService, NodeDump, RegistryCaller, UpdatesService};
use auth_gateway::http::client_cert::ClientCertificateError;
use auth_gateway::MachineCertificate;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::put;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use super::origin;
use crate::auth::ClientIp;

/// The path, as the API sees it (Traefik strips `/api`).
pub const ROLE_BACKUPS_PATH: &str = "/internal/machines/role-backups/{module}/{id}";

/// The longest error taken from a machine.
const MAX_ERROR: usize = 512;

/// Mount the route; the certificates' trust is the registry's extension.
pub fn routes(machines: MachinesService, updates: UpdatesService) -> Router {
    Router::new()
        .route(ROLE_BACKUPS_PATH, put(report_handler))
        .with_state((machines, updates))
}

#[derive(Deserialize)]
struct Volume {
    volume: String,
    bytes: u64,
    sha256: String,
}

#[derive(Deserialize)]
struct Report {
    state: String,
    #[serde(default)]
    volumes: Vec<Volume>,
    #[serde(default)]
    error: Option<String>,
}

fn refusal(status: StatusCode, why: &str) -> Response {
    (status, Json(json!({ "error": why }))).into_response()
}

async fn report_handler(
    State((machines, updates)): State<(MachinesService, UpdatesService)>,
    Path((module, id)): Path<(String, String)>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    presented: Result<MachineCertificate, ClientCertificateError>,
    body: Bytes,
) -> Response {
    let presented = match presented {
        Ok(presented) => presented,
        Err(refused) => return refused.into_response(),
    };
    let machine = match machines
        .registry_caller(&presented, &origin(ip, &headers))
        .await
    {
        Ok(RegistryCaller::Approved(machine)) => *machine,
        Ok(_) => return refusal(StatusCode::FORBIDDEN, "not an approved machine"),
        Err(e) => {
            tracing::error!("role-backups: the machine of a certificate: {e:?}");
            return refusal(StatusCode::SERVICE_UNAVAILABLE, "try again later");
        }
    };
    let Some(dump) = serde_json::from_slice::<Report>(&body)
        .ok()
        .and_then(node_dump)
    else {
        return refusal(StatusCode::BAD_REQUEST, "not a role backup's report");
    };
    let role = machine.role.as_str();
    if updates.report_role_backup(&machine.name, role, &module, &id, dump) {
        StatusCode::NO_CONTENT.into_response()
    } else {
        refusal(
            StatusCode::NOT_FOUND,
            "no such role backup for this machine",
        )
    }
}

/// The report, when it is one: a checked dump names its volumes, each
/// with a SHA-256; a failed one says why, briefly.
fn node_dump(r: Report) -> Option<NodeDump> {
    match r.state.as_str() {
        "checked" => {
            let hex = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
            let good = !r.volumes.is_empty() && r.volumes.iter().all(|v| hex(&v.sha256));
            good.then(|| {
                NodeDump::Checked(
                    r.volumes
                        .into_iter()
                        .map(|v| DumpedVolume {
                            volume: v.volume,
                            bytes: v.bytes,
                            sha256: v.sha256.to_ascii_lowercase(),
                        })
                        .collect(),
                )
            })
        }
        "failed" => {
            let why: String = r
                .error
                .unwrap_or_default()
                .chars()
                .take(MAX_ERROR)
                .collect();
            Some(NodeDump::Failed(why))
        }
        _ => None,
    }
}
