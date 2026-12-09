//! A lake that grows by pools (decision 0091, point 3; the load test of
//! 2026-12-09, finding 8). The lake starts on one machine of role `lake`,
//! the main pool's, with the drives it joined with
//! ([`Machine::drives`]). It grows by a pool: a set of new machines, named
//! in a plan before any of them joins ([`PoolPlan`]), each joining with a
//! token that names the pool and the node. RustFS (as MinIO) takes a pool
//! only whole and never in another place of the list: so a plan enters the
//! lake ([`layout`]) once every one of its nodes is approved with the same
//! drives, in the order the plans were made, and stays in it for good (its
//! drives are kept when it forms). Every machine of the lake is then given
//! the same list ([`LakeLayout::spec`]); a machine of a plan that has not
//! formed waits. A pool leaves the lake only after its decommission
//! completed (core decision 0108): its plan is then removed, out of the list
//! for good, and its machines wait to be retired.
//!
//! What RustFS 1.0.5 takes, verified (`lake-rustfs`
//! `tools/verify/rustfs_pools.sh`): a pool is one pattern, so the nodes of
//! a pool of several are one name with consecutive numbers (`lake-3`,
//! `lake-4`: `https://lake-{3...4}:9000/data/1`), and a pool of one node
//! needs two drives or more; a pool may be smaller than the first (two
//! drives beside four); the first pool of one node and one drive never
//! grows.

use std::time::SystemTime;

use crate::domain::machine::{is_label, Machine, MachineRole, MachineState};
use crate::domain::{AdminId, RepositoryError};

pub use crate::domain::machine_install::MAIN_POOL;

/// The most nodes a planned pool has: a bound against a mistaken request.
pub const MAX_POOL_NODES: usize = 16;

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
    /// No node, or more than [`MAX_POOL_NODES`].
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
    if nodes.is_empty() || nodes.len() > MAX_POOL_NODES {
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

/// The lake's pools, the main one first, and what waits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LakeLayout {
    /// Every pool, in order, when the lake has more than one; empty for a
    /// lake of one pool (its machine runs as it always did).
    pub pools: Vec<LayoutPool>,
    /// Plans that formed with this layout: their drives are to be kept.
    pub newly_formed: Vec<(String, u16)>,
    /// Plans not formed, with why, in order.
    pub waiting: Vec<(String, Waiting)>,
    /// Plans removed from the lake after their decommission.
    pub removed: Vec<String>,
}

/// Why a plan has not formed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Waiting {
    /// No main lake machine, or its drives are not known, or it has one
    /// drive (a lake of one drive grows only by a copy).
    MainCannotGrow,
    /// An earlier plan has not formed: pools form in order.
    Earlier,
    /// These nodes are not approved, or did not say their drives.
    Nodes(Vec<String>),
    /// Its nodes have different drives, or a node of a pool of one has
    /// fewer than two.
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

/// The lake's layout from the main lake machine, the plans in the order
/// they were made, and every machine.
pub fn layout(main: Option<&Machine>, plans: &[PoolPlan], machines: &[Machine]) -> LakeLayout {
    let mut out = LakeLayout::default();
    let main_drives = main.and_then(|m| m.drives).filter(|d| *d >= 2);
    let mut pools = Vec::new();
    if let (Some(main), Some(drives)) = (main, main_drives) {
        pools.push(LayoutPool {
            name: MAIN_POOL.into(),
            nodes: vec![main.name.clone()],
            drives,
        });
    }
    for plan in plans {
        if plan.removed.is_some() {
            // Out after its decommission: RustFS starts without a pool
            // that is decommissioned (lake-rustfs
            // `tools/verify/rustfs_decommission.sh`).
            out.removed.push(plan.name.clone());
            continue;
        }
        let formed = match plan.formed {
            Some(f) => Some(f.drives),
            None if main_drives.is_none() => {
                out.waiting
                    .push((plan.name.clone(), Waiting::MainCannotGrow));
                None
            }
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
            pools.push(LayoutPool {
                name: plan.name.clone(),
                nodes: plan.nodes.clone(),
                drives,
            });
        }
    }
    if pools.len() > 1 {
        out.pools = pools;
    }
    out
}

/// The drives of every node of `plan` when each is an approved lake
/// machine of that pool with the same drives.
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
    let first = drives[0];
    let single_too_small = plan.nodes.len() == 1 && first < 2;
    if drives.iter().any(|d| *d != first) || single_too_small {
        return Err(Waiting::Drives);
    }
    Ok(first)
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
