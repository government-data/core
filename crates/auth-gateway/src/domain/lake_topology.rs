//! A lake that grows by pools (decision 0091, point 3; core decision 0110).
//! The lake starts on one machine of role `lake` with one disk (and an
//! optional DRBD copy, decision 0109) and grows that disk. Near its size
//! limit it moves, once, into a pool of four machines of one disk each
//! ([`crate::domain::lake_move`]); from then on it grows by more such
//! pools. Each pool is planned before any of its nodes joins
//! ([`PoolPlan`]), each node joining with a token that names the pool and
//! the node. RustFS (as MinIO) takes a pool only whole and never in another
//! place of the list: so a plan enters the lake ([`layout`]) once every one
//! of its nodes is approved with one drive, the move's pool first and the
//! others in the order the plans were made, and stays in it for good. While
//! the move is under way its pool forms alone, a lake of its own beside the
//! source. Every machine of the lake is then given the same list
//! ([`LakeLayout::spec`]); a machine of a plan that has not formed waits. A
//! pool leaves the lake only after its decommission completed (core
//! decision 0108): its plan is then removed, out of the list for good, and
//! its machines wait to be retired.
//!
//! What RustFS 1.0.7 takes, verified (`lake-rustfs`
//! `tools/verify/rustfs_pools.sh`, `rustfs_move.sh`, `rustfs_expand.sh`): a
//! pool is one pattern, so its nodes are one name with consecutive numbers
//! (`lake-p1` … `lake-p4`: `https://lake-p{1...4}:9000/data/1`); four
//! nodes of one drive are one erasure set with two parity drives, which
//! reads and writes with one node down.

use std::time::SystemTime;

use crate::domain::machine::{is_label, Machine, MachineRole, MachineState};
use crate::domain::{AdminId, RepositoryError};

pub use crate::domain::machine_install::MAIN_POOL;

use super::lake_move::{MoveStage, POOL_NODES};

/// The most drives a lake node has (`lake-rustfs`'s own bound).
pub const MAX_NODE_DRIVES: u16 = 32;

/// A pool to add to the lake, as planned, and once formed with its nodes'
/// drives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolPlan {
    pub name: String,
    /// In order, one name with consecutive numbers when several.
    pub nodes: Vec<String>,
    /// Set when it formed: its place in the lake is then until it is
    /// removed.
    pub formed: Option<FormedPool>,
    /// When a person started taking it out (its decommission), while that
    /// is not canceled.
    pub decommissioning: Option<SystemTime>,
    /// When it left the lake, its decommission complete (core decision
    /// 0108): out of the layout for good, its nodes then wait to be retired.
    pub removed: Option<SystemTime>,
}

impl PoolPlan {
    /// A pool in the lake now: formed and not removed.
    pub fn in_lake(&self) -> bool {
        self.formed.is_some() && self.removed.is_none()
    }
}

/// A plan that formed: when, and the drives each of its nodes has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormedPool {
    pub at: SystemTime,
    pub drives: u16,
}

/// Why a plan was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanRefusal {
    /// Not a name, or the main pool's.
    Name,
    /// Not exactly [`POOL_NODES`] distinct nodes.
    Nodes,
    /// A node's name is not a host's.
    NodeName,
    /// Several nodes that are not one name with consecutive numbers.
    NotConsecutive,
}

/// Whether `name` can be a node's: its certificate's CN and a name its
/// peers resolve.
fn is_host_name(name: &str) -> bool {
    is_label(name) && !name.starts_with('-') && !name.ends_with('-')
}

/// `name`'s prefix and number: `lake-3` → (`lake-`, 3); `None` without a
/// number, with a leading zero or with no prefix.
fn numbered(name: &str) -> Option<(&str, u32)> {
    let digits = name.bytes().rev().take_while(u8::is_ascii_digit).count();
    let (prefix, number) = name.split_at(name.len() - digits);
    if prefix.is_empty() || number.is_empty() || (number.len() > 1 && number.starts_with('0')) {
        return None;
    }
    number.parse().ok().map(|n| (prefix, n))
}

/// The plan's nodes, checked: trimmed, blanks ignored, in order.
pub fn check_plan(name: &str, nodes: &[String]) -> Result<Vec<String>, PlanRefusal> {
    if !is_host_name(name) || name == MAIN_POOL {
        return Err(PlanRefusal::Name);
    }
    let nodes: Vec<String> = nodes
        .iter()
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .collect();
    let mut distinct = nodes.clone();
    distinct.sort();
    distinct.dedup();
    if nodes.len() != POOL_NODES || distinct.len() != nodes.len() {
        return Err(PlanRefusal::Nodes);
    }
    if !nodes.iter().all(|n| is_host_name(n)) {
        return Err(PlanRefusal::NodeName);
    }
    if nodes.len() > 1 {
        let Some((prefix, first)) = numbered(&nodes[0]) else {
            return Err(PlanRefusal::NotConsecutive);
        };
        let consecutive = nodes
            .iter()
            .zip(first..)
            .all(|(node, n)| numbered(node) == Some((prefix, n)));
        if !consecutive {
            return Err(PlanRefusal::NotConsecutive);
        }
    }
    Ok(nodes)
}

/// One pool of the lake as every node is given it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutPool {
    pub name: String,
    pub nodes: Vec<String>,
    pub drives: u16,
}

/// The lake's pools, the move's first, and what waits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LakeLayout {
    /// Every pool, in order, once the lake moved into pools; while the move
    /// is under way, its pool alone (a lake of its own beside the source);
    /// empty before (the lake's machine runs as it always did).
    pub pools: Vec<LayoutPool>,
    /// Plans that formed with this layout: their drives are to be kept.
    pub newly_formed: Vec<(String, u16)>,
    /// Plans not formed, with why, in order.
    pub waiting: Vec<(String, Waiting)>,
    /// Plans removed from the lake after their decommission.
    pub removed: Vec<String>,
    /// While the lake moves into pools and before the switch: the move's
    /// pool's nodes, which the source's gates reach for the replication.
    pub move_targets: Option<(String, Vec<String>)>,
}

/// Why a plan has not formed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Waiting {
    /// The lake has not moved into pools, and this is not the move's pool.
    NotMoved,
    /// An earlier plan has not formed: pools form in order.
    Earlier,
    /// These nodes are not approved, or did not say their drives.
    Nodes(Vec<String>),
    /// A node said more than one drive.
    Drives,
}

impl LakeLayout {
    /// `QD_LAKE_POOLS`: each pool `<node>[,<node>…]:<drives>`,
    /// space-separated, in order; empty for a lake of one pool.
    pub fn spec(&self) -> String {
        self.pools
            .iter()
            .map(|p| format!("{}:{}", p.nodes.join(","), p.drives))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Whether `machine` is a node of one of the pools.
    pub fn has_node(&self, machine: &str) -> bool {
        self.pools
            .iter()
            .any(|p| p.nodes.iter().any(|n| n == machine))
    }

    /// The plan `pool` if it waits.
    pub fn waits(&self, pool: &str) -> bool {
        self.waiting.iter().any(|(name, _)| name == pool)
    }

    /// Whether the plan `pool` was removed from the lake.
    pub fn was_removed(&self, pool: &str) -> bool {
        self.removed.iter().any(|name| name == pool)
    }
}

/// The lake's layout from where it stands with respect to the move
/// (`stage`), the plans in the order they were made, and every machine.
pub fn layout(stage: &MoveStage, plans: &[PoolPlan], machines: &[Machine]) -> LakeLayout {
    let mut out = LakeLayout::default();
    let first = match stage {
        MoveStage::None => None,
        MoveStage::Target(p) | MoveStage::Moved(p) => Some(p.as_str()),
    };
    if let MoveStage::Target(p) = stage {
        let nodes = plans.iter().find(|x| x.name == *p).map(|x| x.nodes.clone());
        out.move_targets = nodes.map(|n| (p.clone(), n));
    }
    // The move's pool first, then the others in their order.
    let ordered = plans
        .iter()
        .filter(|p| Some(p.name.as_str()) == first)
        .chain(plans.iter().filter(|p| Some(p.name.as_str()) != first));
    for plan in ordered {
        if plan.removed.is_some() {
            // Out after its decommission: RustFS starts without a pool
            // that is decommissioned (lake-rustfs
            // `tools/verify/rustfs_decommission.sh`).
            out.removed.push(plan.name.clone());
            continue;
        }
        let is_first = Some(plan.name.as_str()) == first;
        let formed = match plan.formed {
            _ if !is_first && !stage.moved() => {
                out.waiting.push((plan.name.clone(), Waiting::NotMoved));
                None
            }
            Some(f) => Some(f.drives),
            None if !out.waiting.is_empty() => {
                out.waiting.push((plan.name.clone(), Waiting::Earlier));
                None
            }
            None => match ready(plan, machines) {
                Ok(drives) => {
                    out.newly_formed.push((plan.name.clone(), drives));
                    Some(drives)
                }
                Err(why) => {
                    out.waiting.push((plan.name.clone(), why));
                    None
                }
            },
        };
        if let Some(drives) = formed {
            out.pools.push(LayoutPool {
                name: plan.name.clone(),
                nodes: plan.nodes.clone(),
                drives,
            });
        }
    }
    out
}

/// The drives of every node of `plan` when each is an approved lake
/// machine of that pool with one drive.
fn ready(plan: &PoolPlan, machines: &[Machine]) -> Result<u16, Waiting> {
    let mut missing = Vec::new();
    let mut drives = Vec::new();
    for node in &plan.nodes {
        let found = machines.iter().find(|m| {
            m.name == *node
                && m.role == MachineRole::Lake
                && m.state == MachineState::Approved
                && m.pool.as_deref() == Some(plan.name.as_str())
        });
        match found.and_then(|m| m.drives) {
            Some(d) => drives.push(d),
            None => missing.push(node.clone()),
        }
    }
    if !missing.is_empty() {
        return Err(Waiting::Nodes(missing));
    }
    if drives.iter().any(|d| *d != 1) {
        return Err(Waiting::Drives);
    }
    Ok(1)
}

/// Port: the lake's pool plans, in the current tenant.
#[async_trait::async_trait]
pub trait PoolPlans: Send + Sync {
    /// Every plan, in the order they were made.
    async fn all(&self) -> Result<Vec<PoolPlan>, RepositoryError>;

    /// Make the plan `name` of `nodes`, after every other; `false` when one
    /// of that name exists already (nothing changed).
    async fn define(
        &self,
        name: &str,
        nodes: &[String],
        by: &AdminId,
        at: SystemTime,
    ) -> Result<bool, RepositoryError>;

    /// Keep that `name` formed, with its nodes' `drives`; a plan formed
    /// already keeps what it had.
    async fn formed(&self, name: &str, drives: u16, at: SystemTime) -> Result<(), RepositoryError>;

    /// Keep that `name`'s decommission started at `at`, or none (`None`);
    /// `false` when it is not a pool in the lake (nothing changed).
    async fn decommissioning(
        &self,
        name: &str,
        at: Option<SystemTime>,
    ) -> Result<bool, RepositoryError>;

    /// Keep that `name` left the lake at `at`, for good; `false` when it is
    /// not a pool in the lake (nothing changed).
    async fn removed(&self, name: &str, at: SystemTime) -> Result<bool, RepositoryError>;
}

#[cfg(test)]
#[path = "lake_topology_tests.rs"]
mod tests;
