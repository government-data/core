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
//! `failed` when that one did not take over there (gap 6). `clock`:
//! `{"offset_ms", "synchronized", "reported_at"}`, the machine's clock
//! minus the core's when its last report came (negative: behind), whether
//! its time service said it is synchronised (`null`: it did not say), and
//! when (2026-12-24; `qd doctor`'s `clock` line).
//!
//! `GET /updater/v1/machines/renew` and `POST /updater/v1/machines/renew`
//! (`qd renew`, 2026-12-11): every approved machine's certificate and where
//! a renewal asked of it stands, `{"machines": [{"name", "role", "serial",
//! "next_serial"?, "not_after"?, "renewal": "asked" | "grace" | "offline"
//! | "legacy" | "agent" | "none", "requested_at"?, "grace_until"?}]}`. The
//! POST (empty object) first asks every machine whose node agent asks the
//! core every minute (the master's node and the joined machines') to renew
//! now ([`application::renewal_followed`]), but one whose certificate
//! before its last renewal is in its grace (`grace`), and a joined one that
//! is offline or whose node agent reports nothing (`offline`, `legacy`).
//! `agent`: the update agent's own, which it renews itself. Times RFC 3339.

use std::collections::HashMap;
use std::time::SystemTime;

use application::{MachinesService, Rollout, RolloutMachine, UpdatesService};
use auth_gateway::http::client_cert::ClientCertificates;
use auth_gateway::MachineState;
use auth_gateway::{Machine, MachineRole, RenewalStand};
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
        .route(
            "/updater/v1/machines/renew",
            get(renewals).post(request_renewals),
        )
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
    let layout = match lake_layout(&machines, &all).await {
        Some(layout) => layout,
        None => return unavailable(),
    };
    let looked: Vec<RolloutMachine> = all
        .iter()
        .filter(|m| m.role.joins())
        .filter_map(|m| {
            let required = match m.state {
                MachineState::Approved => true,
                MachineState::Draining => false,
                _ => return None,
            };
            Some(looked_at(m, required, &layout))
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
            if let Some((clock, at)) = m.clock {
                out["clock"] = json!({
                    "offset_ms": clock.offset_ms,
                    "synchronized": clock.synchronized,
                    "reported_at": at.to_rfc3339(),
                });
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

/// The lake's layout, whose pools' values a lake machine's revision
/// covers; `None` (logged) when it cannot be read.
async fn lake_layout(
    machines: &MachinesService,
    all: &[Machine],
) -> Option<auth_gateway::LakeLayout> {
    match machines.lake_layout(all).await {
        Ok(layout) => Some(layout),
        Err(e) => {
            tracing::warn!(error = ?e, "updater/v1 rollout: the lake's layout");
            None
        }
    }
}

/// A joined machine as the rollout looks at it, with the values its
/// revision covers (a lake machine's pools, as its role-state answer).
fn looked_at(m: &Machine, required: bool, layout: &auth_gateway::LakeLayout) -> RolloutMachine {
    let values = if matches!(
        m.role,
        auth_gateway::MachineRole::Lake | auth_gateway::MachineRole::LakeReplica
    ) {
        MachinesService::lake_pool_values(m, layout)
    } else {
        Default::default()
    };
    RolloutMachine {
        name: m.name.clone(),
        role: m.role.as_str().to_string(),
        required,
        values,
    }
}

/// Where each joined machine's node stands (offline, legacy), by name.
async fn node_stands(
    updates: &UpdatesService,
    machines: &MachinesService,
    all: &[Machine],
) -> Result<HashMap<String, Rollout>, String> {
    let layout = lake_layout(machines, all)
        .await
        .ok_or_else(|| "the lake's layout".to_string())?;
    let looked: Vec<RolloutMachine> = all
        .iter()
        .filter(|m| m.role.joins() && m.state == MachineState::Approved)
        .map(|m| looked_at(m, true, &layout))
        .collect();
    let offered = machines.node_binary().map(|n| n.sha256);
    let stands = updates.rollout(&looked, offered.as_deref()).await?;
    Ok(stands.into_iter().map(|m| (m.name, m.state)).collect())
}

/// Whether a joined machine's node agent would not see a request now.
fn unreachable(node: Option<&Rollout>) -> Option<&'static str> {
    match node {
        Some(Rollout::Offline) => Some("offline"),
        Some(Rollout::Legacy) => Some("legacy"),
        _ => None,
    }
}

fn rfc3339(at: SystemTime) -> String {
    chrono::DateTime::<chrono::Utc>::from(at).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// One machine's line of the answer.
fn renewal_json(
    m: &Machine,
    stand: Option<&RenewalStand>,
    node: Option<&Rollout>,
    now: SystemTime,
) -> Value {
    let requested = stand.and_then(|s| s.requested_at).filter(|at| {
        now.duration_since(*at).unwrap_or_default() <= application::RENEW_REQUEST_LIFETIME
    });
    let grace = stand.and_then(|s| s.grace_until);
    let renewal = if m.role == MachineRole::Updater {
        "agent"
    } else if requested.is_some() {
        "asked"
    } else if grace.is_some() {
        "grace"
    } else {
        unreachable(node).unwrap_or("none")
    };
    let mut out = json!({
        "name": m.name,
        "role": m.role.as_str(),
        "serial": m.cert_serial,
        "renewal": renewal,
    });
    if let Some(next) = &m.cert_serial_next {
        out["next_serial"] = json!(next);
    }
    if let Some(at) = m.cert_not_after {
        out["not_after"] = json!(rfc3339(at));
    }
    if let Some(at) = requested {
        out["requested_at"] = json!(rfc3339(at));
    }
    if let Some(at) = grace {
        out["grace_until"] = json!(rfc3339(at));
    }
    out
}

/// The approved machines' renewals as they stand.
async fn renewal_answer(updates: &UpdatesService, machines: &MachinesService) -> Response {
    let all = match machines.list().await {
        Ok(all) => all,
        Err(e) => {
            tracing::warn!(error = ?e, "updater/v1 renew: the machines");
            return unavailable();
        }
    };
    let approved: Vec<Machine> = all
        .into_iter()
        .filter(|m| m.state == MachineState::Approved)
        .collect();
    let stands = match machines.renewal_stands().await {
        Ok(stands) => stands,
        Err(e) => {
            tracing::warn!(error = ?e, "updater/v1 renew: the renewals");
            return unavailable();
        }
    };
    let nodes = match node_stands(updates, machines, &approved).await {
        Ok(nodes) => nodes,
        Err(e) => {
            tracing::warn!(error = %e, "updater/v1 renew: the machines' nodes");
            return unavailable();
        }
    };
    let now = SystemTime::now();
    let lines: Vec<Value> = approved
        .iter()
        .map(|m| renewal_json(m, stands.get(m.id.as_str()), nodes.get(&m.name), now))
        .collect();
    (
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(json!({ "machines": lines })),
    )
        .into_response()
}

async fn renewals(State((updates, machines)): State<Services>) -> Response {
    renewal_answer(&updates, &machines).await
}

/// Every machine that may be asked, asked; then the answer as `GET`.
async fn request_renewals(State((updates, machines)): State<Services>) -> Response {
    let all = match machines.list().await {
        Ok(all) => all,
        Err(e) => {
            tracing::warn!(error = ?e, "updater/v1 renew: the machines");
            return unavailable();
        }
    };
    let stands = match machines.renewal_stands().await {
        Ok(stands) => stands,
        Err(e) => {
            tracing::warn!(error = ?e, "updater/v1 renew: the renewals");
            return unavailable();
        }
    };
    let nodes = match node_stands(&updates, &machines, &all).await {
        Ok(nodes) => nodes,
        Err(e) => {
            tracing::warn!(error = %e, "updater/v1 renew: the machines' nodes");
            return unavailable();
        }
    };
    let asked: Vec<Machine> = all
        .into_iter()
        .filter(application::renewal_followed)
        .filter(|m| {
            stands
                .get(m.id.as_str())
                .is_none_or(|s| s.grace_until.is_none())
        })
        .filter(|m| unreachable(nodes.get(&m.name)).is_none())
        .collect();
    if let Err(e) = machines.request_renewals(&asked).await {
        tracing::warn!(error = ?e, "updater/v1 renew: asking");
        return unavailable();
    }
    renewal_answer(&updates, &machines).await
}
