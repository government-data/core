//! Settings → Lake, the lake's disk under DRBD and its replicas (core
//! decision 0109), for whoever may do `admin:ManageMachines`; and what a
//! lake machine's node agent and the master's update agent are told of it.
//! The rules are [`MachinesService`]'s; here HTTP is only translated.
//!
//! | Route                                   | Does                                         |
//! | --------------------------------------- | -------------------------------------------- |
//! | `GET /lake/drbd`                        | the lake's nodes, roles, disks, sync, address |
//! | `PUT /lake/drbd/address`                | set or clear the lake's floating address     |
//! | `POST /lake/drbd/nodes/{name}/evict`    | switch the lake away from its primary        |
//! | `POST /lake/drbd/nodes/{name}/remove`   | a lake machine leaves the lake, disk wiped   |
//!
//! A lake machine's spec rides in its `role-state` answer ([`spec_json`]);
//! the master's tiebreaker's in `GET /updater/v1/lake/drbd`
//! ([`crate::updater_v1_lake`]).

use application::{
    reported_disk_state, LakeDrbdError, LakeDrbdNodeView, LakeDrbdView, MachinesService,
};
use auth_gateway::{DrbdLayout, DrbdSpec, Machine, MachineRole, MachineState};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use domain::AdminId;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;

use super::{epoch, origin};
use crate::auth::ClientIp;
use crate::error::ApiError;
use crate::session::CurrentSession;

/// The master as the lake's nodes reach it: its machine's name and the
/// core's address (`QD_CORE_ADDRESS`, else its machine's).
pub fn master(all: &[Machine]) -> Option<(String, String)> {
    let m = all
        .iter()
        .find(|m| m.role == MachineRole::App && m.state != MachineState::Retired)?;
    let address = crate::machines_v1::core_address().or_else(|| m.address.clone())?;
    Some((m.name.clone(), address))
}

fn nodes_json(layout: &DrbdLayout) -> Vec<serde_json::Value> {
    layout
        .peers
        .iter()
        .map(|p| {
            json!({
                "name": p.name,
                "node_id": p.node_id,
                "address": p.address,
                "diskless": p.diskless,
            })
        })
        .collect()
}

/// A lake machine's `lake` in its role-state answer: `{self, node_id,
/// nodes: [{name, node_id, address, diskless}], first, leaving, evict,
/// address, grow_to, rollback, rollback_peer, tool: {sha256}}`
/// (`rollback`: its part in an update's rollback point, `rollback_peer`
/// the other side's node id).
pub fn spec_json(spec: &DrbdSpec, me: &str, tool_sha256: Option<&str>) -> serde_json::Value {
    let mut v = json!({
        "self": me,
        "node_id": spec.node_id,
        "nodes": nodes_json(&spec.layout),
        "first": spec.first,
        "leaving": spec.leaving,
        "evict": spec.evict,
        "address": spec.address,
        "grow_to": spec.grow_to,
        "rollback": spec.rollback.map(auth_gateway::DrbdRollback::as_str),
        "rollback_peer": spec.rollback_peer,
    });
    if let Some(sha) = tool_sha256 {
        v["tool"] = json!({ "sha256": sha });
    }
    v
}

/// The master's tiebreaker's spec: in the layout while two disks are in
/// the lake, else leaving (nothing to do when it never joined).
pub fn tiebreaker_json(layout: &DrbdLayout, me: &str) -> serde_json::Value {
    let tiebreaker = layout.tiebreaker();
    json!({
        "self": me,
        "nodes": if tiebreaker { nodes_json(layout) } else { Vec::new() },
        "leaving": !tiebreaker,
    })
}

/// Each lake machine still in the lake, with what its last report says of
/// the lake's file system (`fs_*`, only where it is mounted: the machine
/// holding the lake) and of where its role backups go (`backups_*`): the
/// update agent's doctor and its update check that the lake's role backup
/// fits (2026-12-12). `stale`: the report is older than three minutes.
pub fn disks_json(view: &LakeDrbdView) -> Vec<serde_json::Value> {
    view.nodes
        .iter()
        .filter(|n| n.state == auth_gateway::DrbdNodeState::Active)
        .map(|n| {
            let r = n.report.clone().unwrap_or(serde_json::Value::Null);
            let u = |k: &str| r.get(k).and_then(serde_json::Value::as_u64);
            json!({
                "machine": n.machine,
                "stale": n.stale || n.report.is_none(),
                "mounted": r.get("mounted").and_then(serde_json::Value::as_bool).unwrap_or(false),
                "fs_bytes": u("fs_bytes"),
                "fs_free_bytes": u("fs_free_bytes"),
                "backups_bytes": u("backups_bytes"),
                "backups_free_bytes": u("backups_free_bytes"),
            })
        })
        .collect()
}

/// The lake's DRBD.
#[derive(Debug, Serialize, ToSchema)]
pub struct LakeDrbdOut {
    /// The lake's floating address (`10.0.0.50/24`), if set.
    address: Option<String>,
    /// Whether the master's diskless tiebreaker is in the resource (two
    /// disks in the lake).
    tiebreaker: bool,
    /// Every lake machine that is a node, by node id.
    nodes: Vec<LakeDrbdNodeOut>,
}

/// One machine of the lake.
#[derive(Debug, Serialize, ToSchema)]
pub struct LakeDrbdNodeOut {
    machine: String,
    /// `lake` (the first machine) or `lake-replica`.
    role: String,
    node_id: u8,
    /// `active`, `leaving` or `left`.
    state: &'static str,
    /// A switch away from it is asked and not done yet.
    evict: bool,
    /// DRBD's role: `Primary` (it holds the lake), `Secondary`, none when
    /// its resource is down or it did not say.
    drbd_role: Option<String>,
    /// Its copy: `UpToDate`, `Inconsistent` (syncing), `Outdated`, …
    disk_state: Option<String>,
    /// While its copy is being written (it is the sync's target): the
    /// share of its disk in sync, 0–100. None on the machine the copy
    /// comes from.
    sync_percent: Option<f64>,
    /// Whether it has quorum (DRBD's own, when it says).
    quorum: Option<bool>,
    /// Its peers as it sees them: `{name, connection, peer_disk}`.
    peers: Vec<serde_json::Value>,
    /// Its disk's, the lake device's and the file system's bytes.
    disk_bytes: Option<u64>,
    fs_bytes: Option<u64>,
    fs_free_bytes: Option<u64>,
    /// Installed kernels with no DRBD module built: a reboot into one
    /// would leave this machine out of the lake.
    kernels_without_drbd: Vec<String>,
    /// When it last said, in Unix epoch seconds.
    reported_at: Option<i64>,
    /// Its last report is older than three minutes (its agent reports every
    /// minute): `drbd_role`, `disk_state`, `sync_percent`, `quorum` and
    /// `peers` are then unknown (null, empty) and `last_drbd_role` /
    /// `last_disk_state` say what it was at `reported_at`.
    stale: bool,
    last_drbd_role: Option<String>,
    last_disk_state: Option<String>,
    /// The last promotion a person forced on it with the core away
    /// (`qd-node lake promote`): `{at, forced}`, if any.
    manual_promotion: Option<serde_json::Value>,
    /// Its part in an update's rollback point (2026-12-13): `aside` /
    /// `apart` (its copy kept apart while the update runs), `take`,
    /// `step_down`, `rejoin` (the lake put back on that copy); none
    /// otherwise.
    rollback: Option<&'static str>,
}

fn device(report: &serde_json::Value) -> Option<&serde_json::Value> {
    report.get("drbd")?.as_array()?.first()
}

/// How far this machine's copy has come while it is the one being written
/// (DRBD's SyncTarget towards the peer holding the lake): its own peer
/// device's `percent-in-sync` for that peer. The source of a sync (the
/// machine holding the lake, up to date) has none: its copy is whole, and
/// its own count of what the peer still lacks is read at another minute
/// than the peer's, so the two would differ.
fn sync_target_percent(connections: &[&serde_json::Value]) -> Option<f64> {
    connections
        .iter()
        .filter_map(|c| c.get("peer_devices")?.as_array()?.first())
        .filter(|p| {
            p.get("replication-state")
                .and_then(|s| s.as_str())
                .is_some_and(is_sync_target)
        })
        .filter_map(|p| p.get("percent-in-sync")?.as_f64())
        .reduce(f64::min)
}

/// DRBD 9's replication states of the side that receives a sync.
fn is_sync_target(state: &str) -> bool {
    matches!(
        state,
        "SyncTarget" | "PausedSyncT" | "StartingSyncT" | "WFBitMapT" | "WFSyncUUID"
    )
}

impl From<LakeDrbdNodeView> for LakeDrbdNodeOut {
    fn from(n: LakeDrbdNodeView) -> Self {
        let r = n.report.clone().unwrap_or(serde_json::Value::Null);
        let resource = device(&r);
        let dev = resource
            .and_then(|d| d.get("devices"))
            .and_then(|d| d.as_array())
            .and_then(|d| d.first());
        let connections: Vec<&serde_json::Value> = resource
            .and_then(|d| d.get("connections"))
            .and_then(|c| c.as_array())
            .map(|c| c.iter().collect())
            .unwrap_or_default();
        let sync_percent = sync_target_percent(&connections);
        let peers = connections
            .iter()
            .map(|c| {
                json!({
                    "name": c.get("name"),
                    "connection": c.get("connection-state"),
                    "peer_disk": c.get("peer_devices")
                        .and_then(|p| p.as_array())
                        .and_then(|p| p.first())
                        .and_then(|p| p.get("peer-disk-state")),
                })
            })
            .collect();
        let u = |k: &str| r.get(k).and_then(serde_json::Value::as_u64);
        let stale = n.stale;
        let drbd_role = r.get("role").and_then(|v| v.as_str()).map(str::to_string);
        let disk_state = reported_disk_state(&r);
        let now = |v: Option<String>| if stale { None } else { v };
        let last = |v: Option<String>| if stale { v } else { None };
        Self {
            machine: n.machine,
            role: n.role.as_str().to_string(),
            node_id: n.node_id,
            state: n.state.as_str(),
            evict: n.evict,
            drbd_role: now(drbd_role.clone()),
            disk_state: now(disk_state.clone()),
            sync_percent: sync_percent.filter(|_| !stale),
            quorum: dev
                .and_then(|d| d.get("quorum"))
                .and_then(|q| q.as_bool())
                .filter(|_| !stale),
            peers: if stale { Vec::new() } else { peers },
            last_drbd_role: last(drbd_role),
            last_disk_state: last(disk_state),
            manual_promotion: r.get("manual_promotion").filter(|p| p.is_object()).cloned(),
            rollback: n.rollback.map(auth_gateway::DrbdRollback::as_str),
            stale,
            disk_bytes: u("disk_bytes"),
            fs_bytes: u("fs_bytes"),
            fs_free_bytes: u("fs_free_bytes"),
            kernels_without_drbd: r
                .get("kernels_without_drbd")
                .and_then(|k| k.as_array())
                .map(|k| {
                    k.iter()
                        .filter_map(|s| s.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            reported_at: n.reported_at.map(epoch),
        }
    }
}

impl From<LakeDrbdView> for LakeDrbdOut {
    fn from(v: LakeDrbdView) -> Self {
        Self {
            address: v.address,
            tiebreaker: v.tiebreaker,
            nodes: v.nodes.into_iter().map(LakeDrbdNodeOut::from).collect(),
        }
    }
}

/// The lake's floating address, or none to clear it.
#[derive(Debug, Deserialize, ToSchema)]
pub struct LakeAddressIn {
    /// An IPv4 address with its prefix (`10.0.0.50/24`); null or empty
    /// clears it (the lake is then reached at its primary's own address).
    address: Option<String>,
}

/// `GET /lake/drbd`: the lake's machines under DRBD.
#[utoipa::path(
    get,
    path = "/lake/drbd",
    responses(
        (status = 200, description = "The lake's DRBD", body = LakeDrbdOut),
        (status = 401, description = "No valid session"),
        (status = 403, description = "Without admin:ManageMachines"),
        (status = 503, description = "This server keeps no DRBD nodes"),
    ),
    tag = "machines",
)]
pub async fn lake_drbd_handler(State(machines): State<MachinesService>) -> Response {
    let all = match machines.list().await {
        Ok(all) => all,
        Err(e) => return ApiError::internal(format!("machines: {e:?}")).into_response(),
    };
    match machines.lake_drbd_view(&all).await {
        Ok(view) => Json(LakeDrbdOut::from(view)).into_response(),
        Err(e) => error(e),
    }
}

/// `PUT /lake/drbd/address`: set or clear the lake's floating address.
#[utoipa::path(
    put,
    path = "/lake/drbd/address",
    request_body = LakeAddressIn,
    responses(
        (status = 204, description = "Kept: the lake's nodes take it within a minute"),
        (status = 422, description = "Not an IPv4 address with its prefix"),
    ),
    tag = "machines",
)]
pub async fn lake_drbd_address_handler(
    State(machines): State<MachinesService>,
    Extension(session): Extension<CurrentSession>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(body): Json<LakeAddressIn>,
) -> Response {
    let (by, from) = (AdminId::new(&session.admin_id), origin(ip, &headers));
    match machines
        .set_lake_address(body.address.as_deref(), &by, &from)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => error(e),
    }
}

/// `POST /lake/drbd/nodes/{name}/evict`: the lake leaves its primary
/// `name` for another machine with an up-to-date copy (a planned switch).
#[utoipa::path(
    post,
    path = "/lake/drbd/nodes/{name}/evict",
    params(("name" = String, Path, description = "The machine holding the lake")),
    responses(
        (status = 204, description = "Asked: its node agent steps down within a minute"),
        (status = 404, description = "No machine of the lake has that name"),
        (status = 409, description = "Not the primary, or no other copy up to date"),
    ),
    tag = "machines",
)]
pub async fn lake_drbd_evict_handler(
    State(machines): State<MachinesService>,
    Extension(session): Extension<CurrentSession>,
    Path(name): Path<String>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
) -> Response {
    let (by, from) = (AdminId::new(&session.admin_id), origin(ip, &headers));
    let all = match machines.list().await {
        Ok(all) => all,
        Err(e) => return ApiError::internal(format!("machines: {e:?}")).into_response(),
    };
    match machines.evict_lake_node(&name, &all, &by, &from).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => error(e),
    }
}

/// `POST /lake/drbd/nodes/{name}/remove`: the lake machine `name` (the
/// first one or a replica) leaves the lake; its disk is wiped when it is
/// there to do it; it can then be retired.
#[utoipa::path(
    post,
    path = "/lake/drbd/nodes/{name}/remove",
    params(("name" = String, Path, description = "The lake machine")),
    responses(
        (status = 204, description = "Asked: it leaves within a minute; a machine silent for more than three minutes is out of the lake once retired"),
        (status = 404, description = "No machine of the lake has that name"),
        (status = 409, description = "It holds the lake (lake_drbd_primary), already leaving (lake_drbd_not_active), no other copy up to date (lake_drbd_no_peer_in_sync), or, for a machine silent for more than three minutes, no other machine holding the lake up to date (lake_drbd_no_peer_holds)"),
    ),
    tag = "machines",
)]
pub async fn lake_drbd_remove_handler(
    State(machines): State<MachinesService>,
    Extension(session): Extension<CurrentSession>,
    Path(name): Path<String>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
) -> Response {
    let (by, from) = (AdminId::new(&session.admin_id), origin(ip, &headers));
    let all = match machines.list().await {
        Ok(all) => all,
        Err(e) => return ApiError::internal(format!("machines: {e:?}")).into_response(),
    };
    match machines.remove_lake_node(&name, &all, &by, &from).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => error(e),
    }
}

fn error(e: LakeDrbdError) -> Response {
    let conflict = |code, key| ApiError::conflict(code, key).into_response();
    match e {
        LakeDrbdError::NotFound => {
            ApiError::not_found(texts::tr!("api.machines.lakeDrbdNotFound")).into_response()
        }
        LakeDrbdError::NotAllowed("address") => {
            super::invalid("address", texts::tr!("api.machines.lakeDrbdAddress"))
        }
        LakeDrbdError::NotAllowed("not_primary") => conflict(
            "lake_drbd_not_primary",
            texts::tr!("api.machines.lakeDrbdNotPrimary"),
        ),
        LakeDrbdError::NotAllowed("no_peer_in_sync") => conflict(
            "lake_drbd_no_peer_in_sync",
            texts::tr!("api.machines.lakeDrbdNoPeerInSync"),
        ),
        LakeDrbdError::NotAllowed("no_peer_holds") => conflict(
            "lake_drbd_no_peer_holds",
            texts::tr!("api.machines.lakeDrbdNoPeerHolds"),
        ),
        LakeDrbdError::NotAllowed("primary") => conflict(
            "lake_drbd_primary",
            texts::tr!("api.machines.lakeDrbdPrimary"),
        ),
        LakeDrbdError::NotAllowed(_) => conflict(
            "lake_drbd_not_active",
            texts::tr!("api.machines.lakeDrbdNotActive"),
        ),
        LakeDrbdError::Unavailable => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "no_lake_drbd",
            texts::tr!("api.machines.lakeDrbdUnavailable"),
        )
        .into_response(),
        LakeDrbdError::Backend(e) => ApiError::internal(format!("lake drbd: {e}")).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use auth_gateway::DrbdPeer;

    fn layout(tb: bool) -> DrbdLayout {
        let mut peers = vec![
            DrbdPeer {
                name: "lake-1".into(),
                node_id: 0,
                address: "10.0.0.11".into(),
                diskless: false,
            },
            DrbdPeer {
                name: "lake-2".into(),
                node_id: 1,
                address: "10.0.0.12".into(),
                diskless: false,
            },
        ];
        if tb {
            peers.push(DrbdPeer {
                name: "qd-master".into(),
                node_id: 31,
                address: "10.0.0.10".into(),
                diskless: true,
            });
        }
        DrbdLayout { peers }
    }

    #[test]
    fn a_lake_machine_is_told_its_spec_and_the_tool() {
        let spec = DrbdSpec {
            layout: layout(true),
            node_id: 1,
            first: false,
            leaving: false,
            evict: false,
            address: Some("10.0.0.50/24".into()),
            grow_to: Some(1024),
            rollback: Some(auth_gateway::DrbdRollback::Apart),
            rollback_peer: None,
        };
        let v = spec_json(&spec, "lake-2", Some("ab"));
        assert_eq!(v["rollback"], "apart");
        assert_eq!(v["self"], "lake-2");
        assert_eq!(v["nodes"].as_array().unwrap().len(), 3);
        assert_eq!(v["nodes"][2]["diskless"], true);
        assert_eq!(v["tool"]["sha256"], "ab");
        assert_eq!(v["grow_to"], 1024);
    }

    #[test]
    fn the_master_is_a_tiebreaker_only_with_two_disks() {
        let v = tiebreaker_json(&layout(true), "qd-master");
        assert_eq!(v["leaving"], false);
        assert_eq!(v["nodes"].as_array().unwrap().len(), 3);
        let v = tiebreaker_json(&layout(false), "qd-master");
        assert_eq!(v["leaving"], true);
        assert!(v["nodes"].as_array().unwrap().is_empty());
    }

    #[test]
    fn a_report_says_the_sync_and_the_peers() {
        let report = json!({
            "role": "Secondary", "disk_bytes": 10, "kernels_without_drbd": ["6.8.0-99"],
            "drbd": [{
                "devices": [{"disk-state": "Inconsistent", "quorum": true}],
                "connections": [{"name": "lake-1", "connection-state": "Connected",
                    "peer_devices": [{"replication-state": "SyncTarget",
                        "percent-in-sync": 42.5, "peer-disk-state": "UpToDate"}]}]
            }]
        });
        let out = LakeDrbdNodeOut::from(LakeDrbdNodeView {
            machine: "lake-2".into(),
            role: MachineRole::LakeReplica,
            node_id: 1,
            state: auth_gateway::DrbdNodeState::Active,
            evict: false,
            report: Some(report),
            reported_at: None,
            stale: false,
            rollback: None,
        });
        assert_eq!(out.sync_percent, Some(42.5));
        assert_eq!(out.disk_state.as_deref(), Some("Inconsistent"));
        assert_eq!(out.quorum, Some(true));
        assert_eq!(out.peers[0]["peer_disk"], "UpToDate");
        assert_eq!(out.kernels_without_drbd, ["6.8.0-99"]);
        assert!(!out.stale && out.last_drbd_role.is_none());
    }

    #[test]
    fn the_source_of_a_sync_says_no_percent() {
        let report = json!({
            "role": "Primary",
            "drbd": [{
                "devices": [{"disk-state": "UpToDate", "quorum": true}],
                "connections": [
                    {"name": "lake-1", "connection-state": "Connected",
                     "peer_devices": [{"replication-state": "SyncSource",
                        "percent-in-sync": 52.9, "peer-disk-state": "Inconsistent"}]},
                    {"name": "qd-master", "connection-state": "Connected",
                     "peer_devices": [{"replication-state": "Established",
                        "percent-in-sync": 100.0, "peer-disk-state": "Diskless"}]}
                ]
            }]
        });
        let out = LakeDrbdNodeOut::from(LakeDrbdNodeView {
            machine: "lake-2".into(),
            role: MachineRole::LakeReplica,
            node_id: 1,
            state: auth_gateway::DrbdNodeState::Active,
            evict: false,
            report: Some(report),
            reported_at: None,
            stale: false,
            rollback: None,
        });
        assert_eq!(out.sync_percent, None, "the holder is whole");
        assert_eq!(out.disk_state.as_deref(), Some("UpToDate"));
        assert!(is_sync_target("PausedSyncT") && !is_sync_target("SyncSource"));
    }

    #[test]
    fn an_old_report_is_unknown_with_what_it_was() {
        let report = json!({
            "role": "Primary", "manual_promotion": {"at": "2026-12-11T10:00:00Z", "forced": false},
            "drbd": [{
                "devices": [{"disk-state": "UpToDate", "quorum": true}],
                "connections": [{"name": "lake-2", "connection-state": "Connected",
                    "peer_devices": [{"peer-disk-state": "UpToDate"}]}]
            }]
        });
        let out = LakeDrbdNodeOut::from(LakeDrbdNodeView {
            machine: "lake-1".into(),
            role: MachineRole::Lake,
            node_id: 0,
            state: auth_gateway::DrbdNodeState::Active,
            evict: false,
            report: Some(report),
            reported_at: None,
            stale: true,
            rollback: None,
        });
        assert!(out.stale);
        assert_eq!(
            (out.drbd_role, out.disk_state, out.quorum),
            (None, None, None)
        );
        assert!(out.peers.is_empty());
        assert_eq!(out.last_drbd_role.as_deref(), Some("Primary"));
        assert_eq!(out.last_disk_state.as_deref(), Some("UpToDate"));
        assert_eq!(out.manual_promotion.unwrap()["forced"], false);
    }

    fn node(
        machine: &str,
        state: auth_gateway::DrbdNodeState,
        stale: bool,
        report: Option<serde_json::Value>,
    ) -> LakeDrbdNodeView {
        LakeDrbdNodeView {
            machine: machine.into(),
            role: MachineRole::LakeReplica,
            node_id: 0,
            state,
            evict: false,
            report,
            reported_at: None,
            stale,
            rollback: None,
        }
    }

    #[test]
    fn the_update_agent_is_told_each_lake_machines_room() {
        use auth_gateway::DrbdNodeState::{Active, Left};
        let view = LakeDrbdView {
            address: None,
            tiebreaker: true,
            nodes: vec![
                node(
                    "lake-1",
                    Active,
                    false,
                    Some(
                        json!({"mounted": true, "fs_bytes": 100, "fs_free_bytes": 40, "backups_bytes": 500, "backups_free_bytes": 70}),
                    ),
                ),
                node(
                    "lake-2",
                    Active,
                    true,
                    Some(
                        json!({"mounted": false, "fs_bytes": null, "backups_bytes": 500, "backups_free_bytes": 300}),
                    ),
                ),
                node("lake-3", Active, false, None),
                node("lake-4", Left, false, Some(json!({"mounted": false}))),
            ],
        };
        let disks = disks_json(&view);
        assert_eq!(disks.len(), 3, "a machine that left is not told");
        assert_eq!(
            disks[0],
            json!({"machine": "lake-1", "stale": false, "mounted": true, "fs_bytes": 100,
                   "fs_free_bytes": 40, "backups_bytes": 500, "backups_free_bytes": 70})
        );
        assert_eq!(disks[1]["stale"], true);
        assert_eq!(disks[1]["mounted"], false);
        assert!(disks[1]["fs_bytes"].is_null());
        assert_eq!(disks[2]["stale"], true, "no report yet: not known");
    }
}
