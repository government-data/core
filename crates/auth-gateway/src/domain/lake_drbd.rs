//! The lake's one disk under DRBD (core decision 0109): which machines are
//! its nodes, with which DRBD node id, and what each last said of itself.
//!
//! Every approved machine of role `lake` or `lake-replica` that runs DRBD
//! (its node agent reports so) is a node of the resource `qd-lake`; the
//! first lake machine takes node id 0, a replica the lowest free id from 1,
//! and the master is the diskless tiebreaker, node id 31, while two disks
//! are in the lake. A node removed by a person is `leaving` until its agent
//! says it left (its disk wiped), then `left`: it is no longer in the
//! layout and is never given an id again, until it is retired.
//!
//! [`drbd_layout`] is pure: from the machines and the nodes it gives the
//! resource every node writes, the tiebreaker's place, and what this
//! machine must do.

use std::time::SystemTime;

use async_trait::async_trait;

use super::lake_drbd_rollback::DrbdRollback;
use super::machine::{Machine, MachineId, MachineRole, MachineState};
use super::RepositoryError;

/// The master's node id, the diskless tiebreaker.
pub const TIEBREAKER_NODE_ID: u8 = 31;
/// The highest node id a lake machine gets.
pub const MAX_LAKE_NODE_ID: u8 = 30;
/// How long a node's report is believed: its agent reports every minute,
/// so three rounds missed. An older report says only what the node was:
/// shown as unknown with its time, never a ground for a change.
pub const DRBD_REPORT_FRESH: std::time::Duration = std::time::Duration::from_secs(180);

/// Where a node is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrbdNodeState {
    /// In the lake.
    Active,
    /// A person removed it: it leaves (promoter off, down, its disk wiped).
    Leaving,
    /// It left: out of the layout, waiting to be retired.
    Left,
}

impl DrbdNodeState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Leaving => "leaving",
            Self::Left => "left",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "active" => Some(Self::Active),
            "leaving" => Some(Self::Leaving),
            "left" => Some(Self::Left),
            _ => None,
        }
    }
}

/// A lake machine's node, as kept.
#[derive(Debug, Clone, PartialEq)]
pub struct DrbdNode {
    pub machine_id: MachineId,
    pub node_id: u8,
    pub state: DrbdNodeState,
    /// A person asked the lake to leave this node (a planned switch): its
    /// promoter steps down once, then this is cleared.
    pub evict: bool,
    /// What its agent last said (`qd-lake-drbd status`), and when.
    pub report: Option<serde_json::Value>,
    pub reported_at: Option<SystemTime>,
    /// Its part in an update's rollback point, and that update's id
    /// ([`DrbdRollback`]).
    pub rollback: Option<DrbdRollback>,
    pub rollback_for: Option<String>,
}

impl DrbdNode {
    /// Its report when it is no older than [`DRBD_REPORT_FRESH`] at `now`;
    /// none when it is older, or it never said.
    pub fn fresh_report(&self, now: SystemTime) -> Option<&serde_json::Value> {
        let at = self.reported_at?;
        let age = now.duration_since(at).unwrap_or_default();
        (age <= DRBD_REPORT_FRESH)
            .then_some(self.report.as_ref())
            .flatten()
    }

    /// Whether it said something once but nothing for longer than
    /// [`DRBD_REPORT_FRESH`] at `now`.
    pub fn stale(&self, now: SystemTime) -> bool {
        self.report.is_some() && self.fresh_report(now).is_none()
    }
}

/// The DRBD nodes and the lake's floating address.
#[async_trait]
pub trait LakeDrbdStore: Send + Sync {
    /// Every node kept, any state.
    async fn nodes(&self) -> Result<Vec<DrbdNode>, RepositoryError>;

    /// Give `machine` the node id `node_id`, active; `false` when the
    /// machine has a node already or the id is taken (nothing changed).
    async fn assign(&self, machine: &MachineId, node_id: u8) -> Result<bool, RepositoryError>;

    /// Keep what `machine`'s agent said; nothing for a machine without a
    /// node.
    async fn report(
        &self,
        machine: &MachineId,
        report: &serde_json::Value,
        at: SystemTime,
    ) -> Result<(), RepositoryError>;

    /// Put `machine`'s node in `state`; `false` without a node.
    async fn set_state(
        &self,
        machine: &MachineId,
        state: DrbdNodeState,
    ) -> Result<bool, RepositoryError>;

    /// Ask (or stop asking) `machine`'s promoter to step down.
    async fn set_evict(&self, machine: &MachineId, evict: bool) -> Result<bool, RepositoryError>;

    /// Give `machine`'s node its part in the update `update`'s rollback
    /// point, or clear it (`None`); `false` without a node.
    async fn set_rollback(
        &self,
        machine: &MachineId,
        rollback: Option<(DrbdRollback, &str)>,
    ) -> Result<bool, RepositoryError>;

    /// Forget `machine`'s node (its machine retired).
    async fn forget(&self, machine: &MachineId) -> Result<(), RepositoryError>;

    /// The lake's floating address (`10.0.0.50/24`), if set.
    async fn address(&self) -> Result<Option<String>, RepositoryError>;

    /// Set or clear the lake's floating address.
    async fn set_address(&self, address: Option<&str>) -> Result<(), RepositoryError>;
}

/// One node of the resource as every node writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrbdPeer {
    /// Its machine's name.
    pub name: String,
    pub node_id: u8,
    /// Where the others reach it (its machine's address).
    pub address: String,
    /// The master's tiebreaker, which holds no disk.
    pub diskless: bool,
}

/// The resource the lake's nodes and the tiebreaker write.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DrbdLayout {
    /// Every node in it, by node id: the active and leaving lake machines
    /// whose address is known, and the master's tiebreaker when two of them
    /// hold a disk.
    pub peers: Vec<DrbdPeer>,
}

impl DrbdLayout {
    /// Whether the master's tiebreaker is in it.
    pub fn tiebreaker(&self) -> bool {
        self.peers.iter().any(|p| p.diskless)
    }

    /// How many nodes hold the disk.
    pub fn disks(&self) -> usize {
        self.peers.iter().filter(|p| !p.diskless).count()
    }
}

/// Whether `m` is a machine of the lake that may be a DRBD node: a lake
/// role (a pool of decision 0108 aside), approved or draining.
pub fn is_lake_node(m: &Machine) -> bool {
    matches!(m.role, MachineRole::Lake | MachineRole::LakeReplica)
        && m.pool.is_none()
        && matches!(m.state, MachineState::Approved | MachineState::Draining)
}

/// The node id the machine `m` should get, given the ids `taken`: 0 for
/// the first lake machine (role `lake`) when free, else the lowest free
/// from 1; none when all are taken.
pub fn next_node_id(m: &Machine, taken: &[u8]) -> Option<u8> {
    if m.role == MachineRole::Lake && !taken.contains(&0) {
        return Some(0);
    }
    (1..=MAX_LAKE_NODE_ID).find(|id| !taken.contains(id))
}

/// The resource from every machine `all` and the kept `nodes`; the master
/// (`master`: its name and the address the lake machines reach it at) is
/// the tiebreaker when two nodes hold the disk. A node whose machine is
/// gone, retired or has no address is left out; `left` nodes are out.
pub fn drbd_layout(
    all: &[Machine],
    nodes: &[DrbdNode],
    master: Option<(&str, &str)>,
) -> DrbdLayout {
    let mut peers: Vec<DrbdPeer> = nodes
        .iter()
        .filter(|n| n.state != DrbdNodeState::Left)
        .filter_map(|n| {
            let m = all.iter().find(|m| m.id == n.machine_id)?;
            if !is_lake_node(m) {
                return None;
            }
            Some(DrbdPeer {
                name: m.name.clone(),
                node_id: n.node_id,
                address: m.address.clone()?,
                diskless: false,
            })
        })
        .collect();
    peers.sort_by_key(|p| p.node_id);
    if peers.len() >= 2 {
        if let Some((name, address)) = master {
            peers.push(DrbdPeer {
                name: name.to_string(),
                node_id: TIEBREAKER_NODE_ID,
                address: address.to_string(),
                diskless: true,
            });
        }
    }
    DrbdLayout { peers }
}

/// What one lake machine's agent is told (its `lake` in the role state).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrbdSpec {
    pub layout: DrbdLayout,
    /// The machine's own node id.
    pub node_id: u8,
    /// No other node ever held the lake: its disk gets the file system.
    pub first: bool,
    pub leaving: bool,
    pub evict: bool,
    /// The lake's floating address, if set.
    pub address: Option<String>,
    /// The smallest disk of the active nodes, in bytes, when every one of
    /// them said it: the primary grows the lake to it.
    pub grow_to: Option<u64>,
    /// Its part in an update's rollback point, and the node id of the
    /// other side (the copy kept apart, for the machine that holds the
    /// lake when it steps down or rejoins).
    pub rollback: Option<DrbdRollback>,
    pub rollback_peer: Option<u8>,
}

/// The size of the backing disk a node said it has.
pub fn reported_disk_bytes(report: &serde_json::Value) -> Option<u64> {
    report.get("disk_bytes").and_then(serde_json::Value::as_u64)
}

/// DRBD's role a node said it has (`Primary`, `Secondary`), if any.
pub fn reported_role(report: &serde_json::Value) -> Option<&str> {
    report.get("role").and_then(serde_json::Value::as_str)
}

/// Whether a node said its resource is up (any role).
pub fn reported_up(report: &serde_json::Value) -> bool {
    reported_role(report).is_some()
}

/// The spec for the machine `machine` from the kept `nodes`, `layout` and
/// floating `address`; none when it is not a node.
pub fn drbd_spec(
    machine: &MachineId,
    nodes: &[DrbdNode],
    layout: &DrbdLayout,
    address: Option<&str>,
) -> Option<DrbdSpec> {
    let own = nodes.iter().find(|n| &n.machine_id == machine)?;
    if own.state == DrbdNodeState::Left {
        return None;
    }
    let first = own.node_id == 0 && nodes.iter().all(|n| n.machine_id == *machine);
    let active: Vec<&DrbdNode> = nodes
        .iter()
        .filter(|n| n.state == DrbdNodeState::Active)
        .collect();
    let sizes: Vec<Option<u64>> = active
        .iter()
        .map(|n| n.report.as_ref().and_then(reported_disk_bytes))
        .collect();
    let grow_to = if sizes.iter().all(Option::is_some) {
        sizes.into_iter().flatten().min()
    } else {
        None
    };
    let rollback = own.rollback;
    let rollback_peer = match rollback {
        Some(DrbdRollback::StepDown | DrbdRollback::Rejoin) => nodes
            .iter()
            .find(|n| {
                n.machine_id != own.machine_id
                    && n.rollback_for == own.rollback_for
                    && matches!(
                        n.rollback,
                        Some(DrbdRollback::Aside | DrbdRollback::Apart | DrbdRollback::Take)
                    )
            })
            .map(|n| n.node_id),
        _ => None,
    };
    Some(DrbdSpec {
        rollback,
        rollback_peer,
        layout: layout.clone(),
        node_id: own.node_id,
        first,
        leaving: own.state == DrbdNodeState::Leaving,
        evict: own.evict,
        address: address.map(str::to_string),
        grow_to,
    })
}

#[cfg(test)]
#[path = "lake_drbd_tests.rs"]
mod tests;
