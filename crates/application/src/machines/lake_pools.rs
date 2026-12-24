//! The lake grows by pools (decision 0091, point 3; the load test of
//! 2026-12-09, finding 8): a person plans a pool by its name and its nodes'
//! names and gets a join token for each node; the core keeps the plans and
//! hands every lake machine the layout ([`auth_gateway::layout`]), which a
//! plan enters once every one of its nodes is approved with the same
//! drives, for good.

use std::sync::Arc;

use auth_gateway::{
    check_plan, layout, LakeLayout, Machine, MachineRole, PlanRefusal, PoolPlan, PoolPlans, Waiting,
};

use domain::AdminId;

use super::{IssuedJoinToken, MachinesError, MachinesService, Origin};

/// What a lake machine's modules get from the layout.
pub const POOLS_VALUE: &str = "QD_LAKE_POOLS";
/// The pool a lake machine waits for.
pub const WAITING_VALUE: &str = "QD_LAKE_POOL_WAITING";
/// The pool a lake machine was in, once taken out of the lake (core
/// decision 0108): RustFS does not start, the machine waits to be retired.
pub const REMOVED_VALUE: &str = "QD_LAKE_POOL_REMOVED";
/// Where its RustFS takes the other nodes: every address once the lake has
/// several pools.
pub const PEER_BIND_VALUE: &str = "QD_LAKE_PEER_BIND";
/// While the lake moves into pools (core decision 0110), its side of the
/// move: `source` (a machine of the lake of one disk) or `target` (a node
/// of the move's pool); the gate then routes RustFS's site replication.
pub const MOVE_ROLE_VALUE: &str = "QD_LAKE_MOVE_ROLE";
/// With `source`: the move's pool's nodes, space-separated.
pub const MOVE_TARGETS_VALUE: &str = "QD_LAKE_MOVE_TARGETS";

impl MachinesService {
    /// With the store of the lake's pool plans.
    pub fn with_pool_plans(mut self, plans: Arc<dyn PoolPlans>) -> Self {
        self.pool_plans = Some(plans);
        self
    }

    /// Every plan, in order; none without the store.
    pub async fn pool_plans(&self) -> Result<Vec<PoolPlan>, MachinesError> {
        match &self.pool_plans {
            Some(store) => Ok(store.all().await?),
            None => Ok(Vec::new()),
        }
    }

    /// A token for the node `node` of the lake pool `pool`, which is
    /// planned with `nodes` when it is not yet (then `nodes` is required;
    /// given for a planned pool, it must be its nodes). Refused for the
    /// main pool, a node not of the pool, or when the main lake machine
    /// cannot take a pool (none approved, its drives not said, or one
    /// drive).
    pub async fn issue_lake_pool_token(
        &self,
        pool: &str,
        nodes: Option<&[String]>,
        node: &str,
        by: &AdminId,
        origin: &Origin,
    ) -> Result<IssuedJoinToken, MachinesError> {
        let Some(store) = &self.pool_plans else {
            return Err(MachinesError::Unavailable);
        };
        if !self.can_join() {
            return Err(MachinesError::Unavailable);
        }
        let plans = store.all().await?;
        let planned = match plans.iter().find(|p| p.name == pool) {
            Some(plan) => {
                if let Some(nodes) = nodes {
                    let given = check_plan(pool, nodes).map_err(refusal)?;
                    if given != plan.nodes {
                        return Err(MachinesError::Invalid("nodes"));
                    }
                }
                plan.nodes.clone()
            }
            None => {
                let nodes = nodes.ok_or(MachinesError::Invalid("nodes"))?;
                let nodes = check_plan(pool, nodes).map_err(refusal)?;
                if !nodes.iter().any(|n| n == node) {
                    return Err(MachinesError::Invalid("node"));
                }
                let all = self.registry.list().await?;
                // Before the lake moved into pools, its pools are planned
                // with the move (`start_lake_move`): its first one only.
                if !self.lake_move_stage().await?.moved() {
                    return Err(MachinesError::Invalid("main_pool"));
                }
                let taken = all.iter().any(|m| {
                    nodes.contains(&m.name) && m.state != auth_gateway::MachineState::Retired
                });
                if taken {
                    return Err(MachinesError::Invalid("nodes"));
                }
                if !store.define(pool, &nodes, by, self.clock.now()).await? {
                    // Made at the same moment by another request.
                    return Err(MachinesError::Invalid("pool"));
                }
                tracing::info!(pool, nodes = %nodes.join(","), "a lake pool is planned");
                nodes
            }
        };
        if !planned.iter().any(|n| n == node) {
            return Err(MachinesError::Invalid("node"));
        }
        self.issue_token_for(
            MachineRole::Lake,
            Some(pool.to_string()),
            Some(node.to_string()),
            by,
            origin,
        )
        .await
    }

    /// The lake's layout from every machine `all`, the plans that formed
    /// with it kept for good (and logged). Without the store, the lake of
    /// one pool.
    pub async fn lake_layout(&self, all: &[Machine]) -> Result<LakeLayout, MachinesError> {
        let Some(store) = &self.pool_plans else {
            return Ok(LakeLayout::default());
        };
        let plans = store.all().await?;
        let stage = self.lake_move_stage().await?;
        let out = layout(&stage, &plans, all);
        let now = self.clock.now();
        for (name, drives) in &out.newly_formed {
            store.formed(name, *drives, now).await?;
            tracing::info!(pool = %name, drives, "a lake pool formed: every lake machine is given it");
        }
        for (name, why) in &out.waiting {
            tracing::debug!(pool = %name, why = %waiting_text(why), "a lake pool waits");
        }
        Ok(out)
    }

    /// The values `machine`'s lake modules get from `layout`: the pools when
    /// the lake has several and it is one of their nodes, the pool it waits
    /// for when its own has not formed; none for any other machine.
    pub fn lake_pool_values(
        machine: &Machine,
        layout: &LakeLayout,
    ) -> std::collections::BTreeMap<String, String> {
        let mut values = std::collections::BTreeMap::new();
        if let Some((pool, nodes)) = &layout.move_targets {
            let source = machine.pool.is_none()
                && matches!(machine.role, MachineRole::Lake | MachineRole::LakeReplica);
            if source {
                values.insert(MOVE_ROLE_VALUE.into(), "source".into());
                values.insert(MOVE_TARGETS_VALUE.into(), nodes.join(" "));
            } else if machine.pool.as_deref() == Some(pool.as_str()) {
                values.insert(MOVE_ROLE_VALUE.into(), "target".into());
            }
        }
        if machine.role != MachineRole::Lake {
            return values;
        }
        if let Some(pool) = machine.pool.as_deref() {
            if layout.was_removed(pool) {
                values.insert(REMOVED_VALUE.into(), pool.to_string());
                return values;
            }
            if !layout.has_node(&machine.name) || layout.waits(pool) {
                values.insert(WAITING_VALUE.into(), pool.to_string());
                return values;
            }
        }
        if layout.has_node(&machine.name) {
            values.insert(POOLS_VALUE.into(), layout.spec());
            values.insert(PEER_BIND_VALUE.into(), "0.0.0.0".into());
        }
        values
    }
}

/// The revision a machine is told (`GET …/role-state`, the registry's
/// answer): the role's, and for a lake machine given the lake's pools or
/// the pool it waits for, one over both, so that every lake machine takes
/// the role again within a minute when a pool forms: the new pool's nodes
/// start with the new list, the running nodes only get it in their pools
/// file (RustFS takes it live, [`MachinesService::drive_pool_reload`]).
/// Unchanged for any other machine.
pub fn machine_revision(
    revision: &str,
    values: &std::collections::BTreeMap<String, String>,
) -> String {
    use sha2::{Digest, Sha256};
    let pools = values.get(POOLS_VALUE);
    let waiting = values.get(WAITING_VALUE);
    let removed = values.get(REMOVED_VALUE);
    let moving = values.get(MOVE_ROLE_VALUE);
    if pools.is_none() && waiting.is_none() && removed.is_none() && moving.is_none() {
        return revision.to_string();
    }
    let mut hash = Sha256::new();
    let mut parts = vec![
        revision,
        pools.map_or("", String::as_str),
        waiting.map_or("", String::as_str),
    ];
    // Only when given, so that the revisions of the lake's machines that
    // ran before a pool could be removed stay as they were.
    if let Some(removed) = removed {
        parts.push(removed);
    }
    // Only while the lake moves: the gates take the move's routes, and
    // drop them after.
    if let Some(moving) = moving {
        parts.push(moving);
        parts.push(values.get(MOVE_TARGETS_VALUE).map_or("", String::as_str));
    }
    for part in parts {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Why a plan waits, for the log.
pub fn waiting_text(why: &Waiting) -> String {
    match why {
        Waiting::NotMoved => "the lake has not moved into pools".to_string(),
        Waiting::Earlier => "an earlier pool has not formed".to_string(),
        Waiting::Nodes(nodes) => format!("not approved with their drives: {}", nodes.join(", ")),
        Waiting::Drives => "a node said more than one drive".to_string(),
    }
}

fn refusal(r: PlanRefusal) -> MachinesError {
    match r {
        PlanRefusal::Name => MachinesError::Invalid("pool"),
        PlanRefusal::Nodes | PlanRefusal::NodeName | PlanRefusal::NotConsecutive => {
            MachinesError::Invalid("nodes")
        }
    }
}
