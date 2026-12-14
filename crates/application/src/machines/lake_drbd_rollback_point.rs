//! The pure part of the lake's rollback point for an update
//! ([`super::lake_drbd_rollback`]): what the agent asks, how the lake is
//! kept, which copy is kept apart, and where a rollback point stands from
//! the nodes' reports.

use auth_gateway::{
    reported_apart, reported_connected_to, reported_mounted, reported_role, DrbdNode,
    DrbdNodeState, DrbdRollback, Machine,
};

use super::lake_drbd::reported_disk_state;

/// What the update agent asks of the rollback point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RollbackAction {
    /// Keep a copy apart for the update (again: the same answer).
    SetAside,
    /// Where it stands.
    Read,
    /// The update ended: the copy reconnects.
    Release,
    /// The update is restored: the copy takes the lake back.
    Revert,
}

impl RollbackAction {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "set_aside" => Some(Self::SetAside),
            "read" => Some(Self::Read),
            "release" => Some(Self::Release),
            "revert" => Some(Self::Revert),
            _ => None,
        }
    }
}

/// How the lake is kept for an update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RollbackPath {
    /// The lake runs no DRBD: as before (a dump, or a bucket replica).
    None,
    /// No other copy up to date: the lake is dumped (why).
    Dump(String),
    /// The copy on `machine`, at `state`: `asked` (not disconnected yet),
    /// `apart`, `lost` (it reconnected or its data moved: no rollback point
    /// any more), `reverting`, `reverted`, `released`.
    Replica {
        machine: String,
        state: &'static str,
    },
}

/// An active node whose report is fresh at `now`.
pub(super) fn fresh(
    nodes: &[DrbdNode],
    now: std::time::SystemTime,
) -> Vec<(&DrbdNode, &serde_json::Value)> {
    nodes
        .iter()
        .filter(|n| n.state == DrbdNodeState::Active)
        .filter_map(|n| n.fresh_report(now).map(|r| (n, r)))
        .collect()
}

/// The copy an update would keep apart now: a fresh, active node that is
/// not the lake's holder, up to date and connected to a holder that is up
/// to date itself; the freshest report first, then the lowest node id.
/// Why none, otherwise.
pub fn rollback_candidate<'a>(
    nodes: &'a [DrbdNode],
    all: &[Machine],
    now: std::time::SystemTime,
) -> Result<&'a DrbdNode, String> {
    let live = fresh(nodes, now);
    let name = |n: &DrbdNode| {
        all.iter()
            .find(|m| m.id == n.machine_id)
            .map(|m| m.name.clone())
    };
    let up_to_date = |r: &serde_json::Value| reported_disk_state(r).as_deref() == Some("UpToDate");
    let Some((holder, _)) = live
        .iter()
        .find(|(n, r)| reported_role(r) == Some("Primary") && up_to_date(r) && !n.evict)
    else {
        return Err("no lake machine holds the lake up to date now".into());
    };
    let holder_name = name(holder).unwrap_or_default();
    let mut copies: Vec<&(&DrbdNode, &serde_json::Value)> = live
        .iter()
        .filter(|(n, r)| {
            n.machine_id != holder.machine_id
                && n.rollback.is_none()
                && !n.evict
                && reported_role(r) == Some("Secondary")
                && up_to_date(r)
                && reported_connected_to(r, &holder_name)
        })
        .collect();
    copies.sort_by_key(|(n, _)| (std::cmp::Reverse(n.reported_at), n.node_id));
    copies
        .first()
        .map(|(n, _)| *n)
        .ok_or_else(|| "no other lake machine holds an up-to-date copy now".into())
}

/// Whether a kept copy's data is still the rollback point: its disk up to
/// date or outdated (what a disconnected secondary says), never syncing.
pub(super) fn kept(report: &serde_json::Value) -> bool {
    matches!(
        reported_disk_state(report).as_deref(),
        Some("UpToDate" | "Outdated")
    )
}

pub(super) fn machine_name(all: &[Machine], n: &DrbdNode) -> String {
    all.iter()
        .find(|m| m.id == n.machine_id)
        .map_or_else(|| n.machine_id.as_str().to_string(), |m| m.name.clone())
}

/// Where the update `id`'s rollback point stands.
pub(super) fn standing(
    id: &str,
    nodes: &[DrbdNode],
    all: &[Machine],
    now: std::time::SystemTime,
) -> RollbackPath {
    let mine: Vec<&DrbdNode> = nodes
        .iter()
        .filter(|n| n.rollback_for.as_deref() == Some(id))
        .collect();
    let copy = mine
        .iter()
        .find(|n| matches!(n.rollback, Some(r) if r.kept_apart() || r == DrbdRollback::Take));
    let Some(copy) = copy else {
        return RollbackPath::Replica {
            machine: String::new(),
            state: "released",
        };
    };
    let machine = machine_name(all, copy);
    let report = copy.fresh_report(now);
    let state = match copy.rollback {
        Some(DrbdRollback::Aside) => "asked",
        Some(DrbdRollback::Apart) => match report {
            Some(r) if reported_apart(r) && kept(r) => {
                if mine
                    .iter()
                    .any(|n| n.rollback == Some(DrbdRollback::StepDown))
                {
                    "reverting"
                } else {
                    "apart"
                }
            }
            // No word for three minutes: not known to be lost yet.
            None => "apart",
            Some(_) => "lost",
        },
        _ => match report {
            Some(r) if reported_role(r) == Some("Primary") && reported_mounted(r) => "reverted",
            _ => "reverting",
        },
    };
    RollbackPath::Replica { machine, state }
}
