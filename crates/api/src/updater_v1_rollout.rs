//! `GET /updater/v1/machines/rollout` (gap 5 of the update tests,
//! 2026-12-09), for the update agent's certificate alone, as the rest of
//! [`crate::updater_v1`]: where each joined machine stands against the
//! release its role should run ([`application::UpdatesService::rollout`]).
//!
//! `{"machines": [{"name", "role", "required", "state": "current" |
//! "updating" | "failed" | "legacy" | "offline", "detail"?, "revision",
//! "reported"?, "logs"?, "node"?: {"version", "sha256", "self_update"},
//! "node_offered"?}]}`: every approved machine (`required`) and every draining
//! one (not required: it is being taken out) whose role an installed module
//! declares. `legacy`: its node agent calls but never reports (older than
//! this core); `offline`: no call in three minutes. `logs` (failed only):
//! the last lines of its unhealthy modules' failing containers, as it
//! reported them, for the update's outcome. `node`: the machine's qd-node
//! as it reported it; `node_offered`: the one this core serves. A machine
//! whose qd-node replaces itself is `updating` until it runs that one, and
//! `failed` when that one did not take over there (gap 6).

use application::{MachinesService, Rollout, RolloutMachine, UpdatesService};
use auth_gateway::http::client_cert::ClientCertificates;
use auth_gateway::MachineState;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::updater_v1::{require_updater, unavailable, Gate};

type Services = (UpdatesService, MachinesService);

/// Mount the call.
pub fn routes(
    updates: UpdatesService,
    machines: MachinesService,
    certificates: ClientCertificates,
) -> Router {
    Router::new()
        .route("/updater/v1/machines/rollout", get(rollout))
        .with_state((updates, machines.clone()))
        .layer(axum::middleware::from_fn_with_state(
            Gate::new(machines, certificates),
            require_updater,
        ))
}

async fn rollout(State((updates, machines)): State<Services>) -> Response {
    let all = match machines.list().await {
        Ok(all) => all,
        Err(e) => {
            tracing::warn!(error = ?e, "updater/v1 rollout: the machines");
            return unavailable();
        }
    };
    let looked: Vec<RolloutMachine> = all
        .into_iter()
        .filter(|m| m.role.joins())
        .filter_map(|m| {
            let required = match m.state {
                MachineState::Approved => true,
                MachineState::Draining => false,
                _ => return None,
            };
            Some(RolloutMachine {
                name: m.name,
                role: m.role.as_str().to_string(),
                required,
            })
        })
        .collect();
    let offered = machines.node_binary().map(|n| n.sha256);
    let stands = match updates.rollout(&looked, offered.as_deref()).await {
        Ok(stands) => stands,
        Err(e) => {
            tracing::warn!(error = %e, "updater/v1 rollout: the installed modules");
            return unavailable();
        }
    };
    let machines: Vec<Value> = stands
        .into_iter()
        .map(|m| {
            let (state, detail) = match m.state {
                Rollout::Current => ("current", None),
                Rollout::Updating => ("updating", None),
                Rollout::Failed(why) => ("failed", Some(why)),
                Rollout::Legacy => ("legacy", None),
                Rollout::Offline => ("offline", None),
            };
            let mut out = json!({
                "name": m.name,
                "role": m.role,
                "required": m.required,
                "state": state,
                "revision": m.revision,
            });
            if let Some(detail) = detail {
                out["detail"] = json!(detail);
            }
            if let Some(reported) = m.reported {
                out["reported"] = json!(reported);
            }
            if let Some(logs) = m.logs {
                out["logs"] = json!(logs);
            }
            if let Some(node) = m.node {
                out["node"] = json!({
                    "version": node.version,
                    "sha256": node.sha256,
                    "self_update": node.self_update,
                });
            }
            if let Some(offered) = &offered {
                out["node_offered"] = json!(offered);
            }
            out
        })
        .collect();
    (
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(json!({ "machines": machines })),
    )
        .into_response()
}
