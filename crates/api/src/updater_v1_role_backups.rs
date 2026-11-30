//! `updater/v1`'s calls for the backup of a role's critical volume
//! (quality-sdk decision 0020), on the internal entry point, for the update
//! agent's certificate alone, as the rest of [`crate::updater_v1`]:
//!
//! | Call                                                 | Does                          |
//! | ---------------------------------------------------- | ----------------------------- |
//! | `POST /updater/v1/modules/{module}/role-backups`     | asks the role's machines      |
//! | `GET /updater/v1/modules/{module}/role-backups/{id}` | where it stands               |
//!
//! The request is `{"id": <the master's backup id>, "volumes": [{"role",
//! "service", "path", "volume"}]}`; asked again with the same id it is the
//! same request (`204` both times). The answer of the `GET` is `{"state":
//! "pending" | "checked" | "failed", "machines": [{"name", "state":
//! "pending" | "checked" | "failed", "volumes"?: [{"volume", "bytes",
//! "sha256"}], "error"?}], "error"?}`: checked only when every approved
//! machine of each role reports checked; `404` for an id that is not the
//! request held (asked before an API restart: ask again).

use application::{
    MachinesService, NodeDump, RoleBackupState, RoleVolume, UpdatesError, UpdatesService,
};
use auth_gateway::http::client_cert::ClientCertificates;
use auth_gateway::MachineState;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::updater_v1::{refusal, require_updater, unavailable, Gate};

/// The largest body taken: sixteen volumes, with room.
const BODY_LIMIT: usize = 16 * 1024;

type Services = (UpdatesService, MachinesService);

/// Mount the calls.
pub fn routes(
    updates: UpdatesService,
    machines: MachinesService,
    certificates: ClientCertificates,
) -> Router {
    Router::new()
        .route(
            "/updater/v1/modules/{module}/role-backups",
            post(request).layer(axum::extract::DefaultBodyLimit::max(BODY_LIMIT)),
        )
        .route(
            "/updater/v1/modules/{module}/role-backups/{id}",
            get(outcome),
        )
        .with_state((updates, machines.clone()))
        .layer(axum::middleware::from_fn_with_state(
            Gate::new(machines, certificates),
            require_updater,
        ))
}

#[derive(Deserialize)]
struct Volume {
    role: String,
    service: String,
    path: String,
    volume: String,
}

#[derive(Deserialize)]
struct Body {
    id: String,
    volumes: Vec<Volume>,
}

/// `POST /updater/v1/modules/{module}/role-backups`.
async fn request(
    State((updates, _)): State<Services>,
    Path(module): Path<String>,
    body: Bytes,
) -> Response {
    let Ok(body) = serde_json::from_slice::<Body>(&body) else {
        return refusal(StatusCode::BAD_REQUEST, "not an id and a list of volumes");
    };
    let volumes = body
        .volumes
        .into_iter()
        .map(|v| RoleVolume {
            role: v.role,
            service: v.service,
            path: v.path,
            volume: v.volume,
        })
        .collect();
    match updates
        .request_role_backup(&module, &body.id, volumes)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(UpdatesError::Invalid(field, why)) => {
            refusal(StatusCode::BAD_REQUEST, format!("{field}: {why}"))
        }
        Err(e) => {
            tracing::warn!(%module, error = %e, "updater/v1 role-backups");
            unavailable()
        }
    }
}

/// `GET /updater/v1/modules/{module}/role-backups/{id}`.
async fn outcome(
    State((updates, machines)): State<Services>,
    Path((module, id)): Path<(String, String)>,
) -> Response {
    let all = match machines.list().await {
        Ok(all) => all,
        Err(e) => {
            tracing::warn!(%module, error = ?e, "updater/v1 role-backups: the machines");
            return unavailable();
        }
    };
    let approved: Vec<(String, String)> = all
        .into_iter()
        .filter(|m| m.state == MachineState::Approved)
        .map(|m| (m.name, m.role.as_str().to_string()))
        .collect();
    let Some(backup) = updates.role_backup(&module, &id, &approved) else {
        return refusal(StatusCode::NOT_FOUND, "no such role backup: ask again");
    };
    let machines: Vec<Value> = backup
        .machines
        .into_iter()
        .map(|(name, dump)| match dump {
            None => json!({ "name": name, "state": "pending" }),
            Some(NodeDump::Checked(volumes)) => {
                let volumes: Vec<Value> = volumes
                    .into_iter()
                    .map(|v| json!({ "volume": v.volume, "bytes": v.bytes, "sha256": v.sha256 }))
                    .collect();
                json!({ "name": name, "state": "checked", "volumes": volumes })
            }
            Some(NodeDump::Failed(why)) => {
                json!({ "name": name, "state": "failed", "error": why })
            }
        })
        .collect();
    let mut out = json!({ "state": state(backup.state), "machines": machines });
    if let Some(error) = backup.error {
        out["error"] = json!(error);
    }
    Json(out).into_response()
}

fn state(s: RoleBackupState) -> &'static str {
    match s {
        RoleBackupState::Pending => "pending",
        RoleBackupState::Checked => "checked",
        RoleBackupState::Failed => "failed",
    }
}
