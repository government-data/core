//! `updater/v1`'s read of the main lake's values for a module of the
//! master (quality-sdk decision 0019, Open 1 ruled 2026-11-30), on the
//! internal entry point, for the update agent's certificate alone, as the
//! rest of [`crate::updater_v1`]:
//!
//! | Call                       | Does                                          |
//! | -------------------------- | --------------------------------------------- |
//! | `GET /updater/v1/lake`     | `{"values": {QD_LAKE_NAME, QD_LAKE_GATE, QD_LAKE_WAREHOUSE}}` |
//! | `GET /updater/v1/machines` | `{"machines": [{"names", "address"}]}`        |
//! | `GET /updater/v1/lake/drbd` | the master's part of the lake's DRBD       |
//! | `POST /updater/v1/lake/drbd/rollback` | an update's rollback point (a copy kept apart) |
//!
//! `values` is `null` until a machine of role `lake` is approved: the
//! agent's `module add` of a module that requires `lake` waits until then.
//! The same values a lake's consumers on joined machines get in the
//! registry answer; none is secret.
//!
//! `machines` is every live machine but the master whose address is known,
//! with its certificate's names (quality-sdk decision 0013, amendment of
//! 2026-11-30): the agent writes them as each master module's `hosts.yml`,
//! as `qd-node` does for a role's modules from the registry answer's
//! `machines`, since containers do not read the host's `/etc/hosts`.

use application::{MachinesService, RollbackAction, RollbackPath};
use auth_gateway::http::client_cert::ClientCertificates;
use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;

use crate::machines::role_values::{lake_values, master_hosts, LakeReach, RoleSettings};
use crate::updater_v1::{require_updater, unavailable, Gate};

/// Mount the call.
pub fn routes(
    machines: MachinesService,
    certificates: ClientCertificates,
    settings: RoleSettings,
) -> Router {
    Router::new()
        .route("/updater/v1/lake", get(lake))
        .route("/updater/v1/machines", get(hosts))
        .route("/updater/v1/lake/drbd", get(drbd))
        .route("/updater/v1/lake/drbd/rollback", post(rollback))
        .with_state((machines.clone(), settings))
        .layer(axum::middleware::from_fn_with_state(
            Gate::new(machines, certificates),
            require_updater,
        ))
}

/// `GET /updater/v1/lake`.
async fn lake(State((machines, settings)): State<(MachinesService, RoleSettings)>) -> Response {
    match machines.list().await {
        Ok(all) => {
            let lake = match LakeReach::now(&machines, &all).await {
                Ok(lake) => lake,
                Err(e) => {
                    tracing::warn!(error = ?e, "updater/v1 lake: the lake's DRBD");
                    return unavailable();
                }
            };
            let values = lake_values(&settings, &all, &lake);
            (
                [(header::CACHE_CONTROL, "no-store")],
                Json(json!({ "values": values })),
            )
                .into_response()
        }
        Err(e) => {
            tracing::warn!(error = ?e, "updater/v1 lake: the machines");
            unavailable()
        }
    }
}

/// `GET /updater/v1/machines`.
async fn hosts(State((machines, _)): State<(MachinesService, RoleSettings)>) -> Response {
    match machines.list().await {
        Ok(all) => {
            let lake = match LakeReach::now(&machines, &all).await {
                Ok(lake) => lake,
                Err(e) => {
                    tracing::warn!(error = ?e, "updater/v1 machines: the lake's DRBD");
                    return unavailable();
                }
            };
            (
                [(header::CACHE_CONTROL, "no-store")],
                Json(json!({ "machines": master_hosts(&all, &lake) })),
            )
                .into_response()
        }
        Err(e) => {
            tracing::warn!(error = ?e, "updater/v1 machines: the machines");
            unavailable()
        }
    }
}

/// `GET /updater/v1/lake/drbd` (core decision 0109): `{"lake": {self,
/// nodes, leaving} | null, "tool": {"sha256", "url"} | null, "kit":
/// {"sums_sha256", "url"} | null, "disks": [{machine, stale, mounted,
/// fs_bytes, fs_free_bytes, backups_bytes, backups_free_bytes}],
/// "rollback_point": {path, machine, state, why}}` (`rollback_point`: how
/// an update would keep the lake now, [`rollback_json`]; `disks`:
/// [`crate::machines::lake_drbd::disks_json`]). `lake` is null while no lake machine
/// is a DRBD node; with two disks in the lake the master is the diskless
/// tiebreaker (`leaving: false`, the nodes), else `leaving: true` (it
/// leaves the resource if it was in it). The agent installs the kit and
/// the tool from the public install routes, checking both hashes.
async fn drbd(State((machines, _)): State<(MachinesService, RoleSettings)>) -> Response {
    let all = match machines.list().await {
        Ok(all) => all,
        Err(e) => {
            tracing::warn!(error = ?e, "updater/v1 lake drbd: the machines");
            return unavailable();
        }
    };
    let Some((name, address)) = crate::machines::lake_drbd::master(&all) else {
        return Json(json!({ "lake": null, "tool": null, "kit": null, "disks": [] }))
            .into_response();
    };
    let nodes = match machines.lake_drbd_nodes().await {
        Ok(nodes) => nodes,
        Err(e) => {
            tracing::warn!(error = ?e, "updater/v1 lake drbd: the nodes");
            return unavailable();
        }
    };
    let lake = if nodes.is_empty() {
        serde_json::Value::Null
    } else {
        let layout = match machines
            .lake_drbd_layout(&all, Some((&name, &address)))
            .await
        {
            Ok(layout) => layout,
            Err(e) => {
                tracing::warn!(error = ?e, "updater/v1 lake drbd: the layout");
                return unavailable();
            }
        };
        crate::machines::lake_drbd::tiebreaker_json(&layout, &name)
    };
    // What each lake machine says of the lake's disk and of its role
    // backups' room; none when it cannot be read (the agent then checks
    // nothing).
    let disks = match machines.lake_drbd_view(&all).await {
        Ok(view) => crate::machines::lake_drbd::disks_json(&view),
        Err(e) => {
            tracing::debug!(error = ?e, "updater/v1 lake drbd: the disks");
            Vec::new()
        }
    };
    let tool = machines
        .lake_tool()
        .map(|t| json!({ "sha256": t.sha256, "url": "/api/install/lake-drbd" }));
    let kit = machines
        .lake_kit_file(application::LAKE_KIT_SUMS)
        .map(|k| json!({ "sums_sha256": k.sha256, "url": "/api/install/lake-kit/" }));
    let point = match machines.lake_rollback_point_now().await {
        Ok(point) => rollback_json(&point),
        Err(e) => {
            tracing::debug!(error = ?e, "updater/v1 lake drbd: the rollback point");
            serde_json::Value::Null
        }
    };
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "lake": lake, "tool": tool, "kit": kit, "disks": disks, "rollback_point": point,
        })),
    )
        .into_response()
}

/// How the lake is kept for an update: `{"path": "none"}` (no DRBD: as
/// before), `{"path": "dump", "why"}` (no other copy up to date: dumped),
/// `{"path": "replica", "machine", "state"}` (the copy on `machine`;
/// `state`: `candidate` before an update, then `asked`, `apart`, `lost`,
/// `reverting`, `reverted`, `released`).
pub fn rollback_json(point: &RollbackPath) -> serde_json::Value {
    match point {
        RollbackPath::None => json!({ "path": "none" }),
        RollbackPath::Dump(why) => json!({ "path": "dump", "why": why }),
        RollbackPath::Replica { machine, state } => {
            json!({ "path": "replica", "machine": machine, "state": state })
        }
    }
}

/// `POST /updater/v1/lake/drbd/rollback` `{"id", "action"}` (the user's
/// ruling of 2026-12-13): `action` `set_aside` (before the backup: keep a
/// copy up to date apart for the update `id`, or say the lake is dumped),
/// `read`, `release` (the update ended: the copy reconnects) or `revert`
/// (the update is restored: the copy takes the lake back). Answers
/// [`rollback_json`]; `400` for another action or an id out of form.
async fn rollback(
    State((machines, _)): State<(MachinesService, RoleSettings)>,
    Json(body): Json<serde_json::Value>,
) -> Response {
    let id = body
        .get("id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let action = body
        .get("action")
        .and_then(serde_json::Value::as_str)
        .and_then(RollbackAction::parse);
    let id_ok = !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'));
    let (true, Some(action)) = (id_ok, action) else {
        return (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({ "error": "id and action (set_aside, read, release, revert)" })),
        )
            .into_response();
    };
    match machines.lake_rollback(id, action).await {
        Ok(point) => Json(rollback_json(&point)).into_response(),
        Err(e) => {
            tracing::warn!(error = ?e, "updater/v1 lake drbd rollback");
            unavailable()
        }
    }
}
