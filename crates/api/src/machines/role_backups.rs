//! A role's machines and the role backups (quality-sdk decision 0020,
//! point 3), with the machine's certificate on Traefik's internal entry
//! point, as it asks for the registry:
//!
//! - `GET /internal/machines/role-backups`: what the machine has still to
//!   dump, `{"role_backups": [{module, id, volumes}]}`, none most of the
//!   time. The node agent asks every minute, beside its registry round of
//!   hours, so a request reaches it well within the update's wait.
//! - `PUT /internal/machines/role-backups/{module}/{id}`: its report,
//!   `{"state": "checked", "volumes": [{"volume", "bytes", "sha256"}]}` or
//!   `{"state": "failed", "error": "…"}`; `204` when taken, `404` for a
//!   request no longer held (an old id) or not of its role. Names, sizes
//!   and digests only: no data, no path.

use application::{DumpedVolume, MachinesService, NodeDump, RegistryCaller, UpdatesService};
use auth_gateway::http::client_cert::ClientCertificateError;
use auth_gateway::MachineCertificate;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;

use super::origin;
use crate::auth::ClientIp;

/// The paths, as the API sees them (Traefik strips `/api`).
pub const PENDING_PATH: &str = "/internal/machines/role-backups";
pub const ROLE_BACKUPS_PATH: &str = "/internal/machines/role-backups/{module}/{id}";

/// The longest error taken from a machine.
const MAX_ERROR: usize = 512;

/// Mount the route; the certificates' trust is the registry's extension.
pub fn routes(machines: MachinesService, updates: UpdatesService) -> Router {
    Router::new()
        .route(PENDING_PATH, get(pending_handler))
        .route(ROLE_BACKUPS_PATH, put(report_handler))
        .with_state((machines, updates))
}

/// The role backups the machine has still to dump and report.
#[derive(Debug, Serialize, ToSchema)]
pub struct PendingRoleBackupsOut {
    role_backups: Vec<RoleBackupOut>,
}

/// A role backup asked of the machine: dump each volume of its role's
/// service, check it, and report under `module` and `id`.
#[derive(Debug, Serialize, ToSchema)]
pub struct RoleBackupOut {
    module: String,
    /// The master's backup id.
    id: String,
    volumes: Vec<RoleVolumeOut>,
}

/// A volume of a role backup.
#[derive(Debug, Serialize, ToSchema)]
pub struct RoleVolumeOut {
    service: String,
    /// Where the service mounts it (`/data`).
    path: String,
    volume: String,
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

/// The approved machine of a certificate, or the answer refusing it.
pub(super) async fn approved(
    machines: &MachinesService,
    presented: Result<MachineCertificate, ClientCertificateError>,
    ip: String,
    headers: &HeaderMap,
) -> Result<auth_gateway::Machine, Box<Response>> {
    let presented = presented.map_err(|refused| Box::new(refused.into_response()))?;
    match machines
        .registry_caller(&presented, &origin(ip, headers))
        .await
    {
        Ok(RegistryCaller::Approved(machine)) => Ok(*machine),
        Ok(_) => Err(Box::new(refusal(
            StatusCode::FORBIDDEN,
            "not an approved machine",
        ))),
        Err(e) => {
            tracing::error!("role-backups: the machine of a certificate: {e:?}");
            Err(Box::new(refusal(
                StatusCode::SERVICE_UNAVAILABLE,
                "try again later",
            )))
        }
    }
}

async fn pending_handler(
    State((machines, updates)): State<(MachinesService, UpdatesService)>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    presented: Result<MachineCertificate, ClientCertificateError>,
) -> Response {
    let machine = match approved(&machines, presented, ip, &headers).await {
        Ok(machine) => machine,
        Err(refused) => return *refused,
    };
    // An older node agent's sign of life (it does not ask for its role's
    // revision): the update agent tells it apart from an offline machine.
    updates.machine_called(&machine.name);
    let role_backups = updates
        .pending_role_backups(&machine.name, machine.role.as_str())
        .into_iter()
        .map(|b| RoleBackupOut {
            module: b.module,
            id: b.id,
            volumes: b
                .volumes
                .into_iter()
                .map(|v| RoleVolumeOut {
                    service: v.service,
                    path: v.path,
                    volume: v.volume,
                })
                .collect(),
        })
        .collect();
    Json(PendingRoleBackupsOut { role_backups }).into_response()
}

async fn report_handler(
    State((machines, updates)): State<(MachinesService, UpdatesService)>,
    Path((module, id)): Path<(String, String)>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    presented: Result<MachineCertificate, ClientCertificateError>,
    body: Bytes,
) -> Response {
    let machine = match approved(&machines, presented, ip, &headers).await {
        Ok(machine) => machine,
        Err(refused) => return *refused,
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
