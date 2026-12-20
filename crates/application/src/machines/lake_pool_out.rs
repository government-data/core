//! The lake's pools as Settings → Lake shows them, and taking one out
//! (core decision 0108, Open: a pool's decommission). A person starts a
//! formed pool's decommission: the lake's adapter asks RustFS to move every
//! object onto the other pools (`lake-admin/1` `POST /pools/decommission`,
//! the pool named by its nodes). It may be canceled (the pool serves
//! again). Once the lake says it is complete, the person removes the pool:
//! its plan leaves the layout for good, every other lake node restarts
//! without it, its own nodes stop RustFS and wait to be retired, which is
//! refused before. The main pool, the lake's first, is never taken out
//! here. Each change is audited as `lake:pool:<what>` on `lake/pool:<name>`.

use std::time::SystemTime;

use auth_gateway::{layout, Lake, LakeLayout, Machine, MoveStage, PoolPlan, Waiting, MAIN_POOL};
use domain::{AdminId, AuditEventType, NewActionAudit};

use crate::lake::{Decommission, LakeAdmin, LakeError, PoolRef, PoolState};

use super::{MachinesError, MachinesService, Origin};

/// One pool of the lake as Settings → Lake shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LakePoolView {
    /// `main`, or the plan's name.
    pub name: String,
    pub nodes: Vec<String>,
    /// Each node's drives, when known.
    pub drives: Option<u16>,
    pub phase: PoolPhase,
    /// When its plan formed, its decommission started, it was removed.
    pub formed_at: Option<SystemTime>,
    pub decommission_started_at: Option<SystemTime>,
    pub removed_at: Option<SystemTime>,
    /// What the lake says of it now, when it answered and runs it.
    pub live: Option<PoolState>,
}

/// Where a pool is in its life.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoolPhase {
    /// The lake's first pool.
    Main,
    /// Planned, not formed yet, and why.
    Waiting(Waiting),
    /// In the lake.
    Formed,
    /// In the lake, its decommission started by a person.
    Decommissioning,
    /// Out of the lake for good; its machines wait to be retired.
    Removed,
}

/// Every pool, and whether the lake answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LakePoolsView {
    pub pools: Vec<LakePoolView>,
    /// Why the lake's own state is missing: not reached, or it does not
    /// serve pools (an older adapter).
    pub lake_error: Option<String>,
}

/// Why a pool could not be taken out, or its decommission changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoolOutError {
    /// No plan of that name.
    NotFound,
    /// Not possible now: `main` (the lake's first), `not_moved` (the lake
    /// has not moved into pools), `not_formed`, `removed`, `not_complete`
    /// (to remove before the lake says it is), `running` (its
    /// decommission runs: cancel it first), `last` (the lake's only pool),
    /// `no_room` (the other pools' free space is less than twice what it
    /// uses) or `rebalancing` (a rebalance runs: stop it first).
    NotAllowed(&'static str),
    /// The lake refused it or did not answer.
    Lake(LakeError),
    /// No adapter or no store of plans here.
    Unavailable,
    Backend(String),
}

impl From<domain::RepositoryError> for PoolOutError {
    fn from(e: domain::RepositoryError) -> Self {
        Self::Backend(e.to_string())
    }
}

impl MachinesService {
    /// Every pool of the lake, the move's first (core decision 0110),
    /// with what the lake says of each now. Before the move, the plans as
    /// they wait or form (the move's target is a lake of its own until the
    /// switch: no pools' state is asked). Nothing is changed.
    pub async fn lake_pools(&self) -> Result<LakePoolsView, PoolOutError> {
        let all = self.registry.list().await?;
        let plans = self.pool_plans().await.map_err(backend)?;
        let stage = self.lake_move_stage().await?;
        let shape = layout(&stage, &plans, &all);
        let first = match &stage {
            MoveStage::Target(p) | MoveStage::Moved(p) => Some(p.clone()),
            MoveStage::None => None,
        };
        let ordered = plans
            .iter()
            .filter(|p| Some(&p.name) == first.as_ref())
            .chain(plans.iter().filter(|p| Some(&p.name) != first.as_ref()));
        if !stage.moved() {
            let pools = ordered.map(|p| plan_view(p, &shape, &[])).collect();
            return Ok(LakePoolsView {
                pools,
                lake_error: None,
            });
        }
        let (live, lake_error) = match self.main_adapter().await {
            Ok(Some(admin)) => match admin.pools_state().await {
                Ok(state) => (state.pools, None),
                Err(e) => (Vec::new(), Some(e.to_string())),
            },
            Ok(None) => (Vec::new(), Some("no lake machine".to_string())),
            Err(PoolOutError::Unavailable) => (Vec::new(), None),
            Err(e) => return Err(e),
        };
        let pools = ordered.map(|p| plan_view(p, &shape, &live)).collect();
        Ok(LakePoolsView { pools, lake_error })
    }

    /// Starts taking the pool `name` out: the lake moves every object off
    /// it. Refused for the main pool, a pool not formed or removed.
    pub async fn decommission_lake_pool(
        &self,
        name: &str,
        by: &AdminId,
        origin: &Origin,
    ) -> Result<PoolState, PoolOutError> {
        let plan = self.plan_in_lake(name).await?;
        let admin = self.reached_adapter().await?;
        let lake = admin.pools_state().await.map_err(PoolOutError::Lake)?;
        room_to_take_out(&lake.pools, &plan.nodes)?;
        let rebalance = admin.rebalance(None).await;
        if rebalance.is_ok_and(|r| r.running) {
            return Err(PoolOutError::NotAllowed("rebalancing"));
        }
        let pool = PoolRef {
            nodes: plan.nodes.clone(),
        };
        let state = admin
            .decommission_pool(&pool)
            .await
            .map_err(PoolOutError::Lake)?;
        let store = self.pool_plans.as_ref().ok_or(PoolOutError::Unavailable)?;
        store.decommissioning(name, Some(self.clock.now())).await?;
        self.audit_pool(name, "decommission", by, origin).await?;
        tracing::info!(pool = name, nodes = %plan.nodes.join(","), "a lake pool's decommission started");
        Ok(state)
    }

    /// Stops the pool's decommission: it serves again; what moved stays.
    pub async fn cancel_lake_pool_decommission(
        &self,
        name: &str,
        by: &AdminId,
        origin: &Origin,
    ) -> Result<PoolState, PoolOutError> {
        let plan = self.plan_in_lake(name).await?;
        let admin = self.reached_adapter().await?;
        let pool = PoolRef {
            nodes: plan.nodes.clone(),
        };
        let state = admin
            .cancel_pool_decommission(&pool)
            .await
            .map_err(PoolOutError::Lake)?;
        let store = self.pool_plans.as_ref().ok_or(PoolOutError::Unavailable)?;
        store.decommissioning(name, None).await?;
        self.audit_pool(name, "decommission-canceled", by, origin)
            .await?;
        tracing::info!(pool = name, "a lake pool's decommission canceled");
        Ok(state)
    }

    /// The pool `name` leaves the lake for good, once the lake says its
    /// decommission is complete: writes pause, the catalog is kept, then
    /// every lake node is given the pools without it at its next round (a
    /// minute), its own nodes stop RustFS, and the catalog is made again
    /// (driven by [`MachinesService::drive_pool_handover`]).
    pub async fn remove_lake_pool(
        &self,
        name: &str,
        by: &AdminId,
        origin: &Origin,
    ) -> Result<(), PoolOutError> {
        let plan = self.plan_in_lake(name).await?;
        let admin = self.reached_adapter().await?;
        let state = admin.pools_state().await.map_err(PoolOutError::Lake)?;
        let live = find_live(&state.pools, &plan.nodes);
        if live.map(|p| p.decommission) != Some(Decommission::Complete) {
            return Err(PoolOutError::NotAllowed("not_complete"));
        }
        // It leaves with writes paused, its catalog kept and made again on
        // the pools left (lake_pool_handover.rs).
        let moves = self.lake_moves.as_ref().ok_or(PoolOutError::Unavailable)?;
        if !moves.start_handover(name, self.clock.now()).await? {
            return Err(PoolOutError::NotAllowed("leaving"));
        }
        self.forget_move_gate();
        self.audit_pool(name, "removed", by, origin).await?;
        tracing::info!(pool = name, nodes = %plan.nodes.join(","),
            "a lake pool leaves the lake: writes pause, its catalog is kept, then every lake machine is given the pools without it");
        Ok(())
    }

    /// Whether `machine` is a node of a pool in the lake: it is retired
    /// only once its pool is removed.
    pub(super) async fn holds_lake_data(&self, machine: &Machine) -> Result<bool, MachinesError> {
        let Some(pool) = machine.pool.as_deref() else {
            return Ok(false);
        };
        let plans = self.pool_plans().await?;
        let plan = plans.iter().find(|p| p.name == pool);
        Ok(plan.is_some_and(|p| p.in_lake() && p.nodes.contains(&machine.name)))
    }

    /// The plan `name`, formed and not removed, in a lake that moved into
    /// pools.
    async fn plan_in_lake(&self, name: &str) -> Result<PoolPlan, PoolOutError> {
        if name == MAIN_POOL {
            return Err(PoolOutError::NotAllowed("main"));
        }
        if !self.lake_move_stage().await?.moved() {
            return Err(PoolOutError::NotAllowed("not_moved"));
        }
        let plans = self.pool_plans().await.map_err(backend)?;
        let plan = plans.into_iter().find(|p| p.name == name);
        let plan = plan.ok_or(PoolOutError::NotFound)?;
        if plan.removed.is_some() {
            return Err(PoolOutError::NotAllowed("removed"));
        }
        if plan.formed.is_none() {
            return Err(PoolOutError::NotAllowed("not_formed"));
        }
        Ok(plan)
    }

    /// The main lake's adapter, where the main lake answers now; `None`
    /// without a main lake.
    pub(super) async fn main_adapter(
        &self,
    ) -> Result<Option<std::sync::Arc<dyn LakeAdmin>>, PoolOutError> {
        let api = self.lake_api.as_ref().ok_or(PoolOutError::Unavailable)?;
        let endpoint = self.main_lake_endpoint().await?;
        Ok(endpoint.map(|e| api.for_lake(&Lake::main(), &e)))
    }

    pub(super) async fn reached_adapter(
        &self,
    ) -> Result<std::sync::Arc<dyn LakeAdmin>, PoolOutError> {
        let admin = self.main_adapter().await?;
        let none = || PoolOutError::Lake(LakeError::Unavailable("no main lake machine".into()));
        admin.ok_or_else(none)
    }

    async fn audit_pool(
        &self,
        name: &str,
        what: &str,
        by: &AdminId,
        origin: &Origin,
    ) -> Result<(), PoolOutError> {
        let event = NewActionAudit {
            event_type: AuditEventType::ResourceChanged,
            admin_id: Some(by.clone()),
            service_account: None,
            job_id: None,
            action: format!("lake:pool:{what}"),
            resource: format!("lake/pool:{name}"),
            ip: origin.ip.clone(),
            user_agent: origin.user_agent.clone(),
            occurred_at: self.clock.now(),
        };
        self.record(event).await.map_err(PoolOutError::from)
    }
}

/// Whether the pool of `nodes` may be taken out of the lake `pools`: the
/// other pools serving (not decommissioning) have free, raw, at least
/// twice what it uses (core decision 0110: room for its data with erasure
/// coding and margin); never the last pool.
fn room_to_take_out(pools: &[PoolState], nodes: &[String]) -> Result<(), PoolOutError> {
    let Some(out) = find_live(pools, nodes) else {
        return Err(PoolOutError::NotAllowed("not_formed"));
    };
    let others: Vec<&PoolState> = pools
        .iter()
        .filter(|p| p.index != out.index && p.decommission == Decommission::None)
        .collect();
    if others.is_empty() {
        return Err(PoolOutError::NotAllowed("last"));
    }
    // Saturating: the lake reports the figures; a sum past u64 is room.
    let free: u64 = others
        .iter()
        .fold(0u64, |sum, p| sum.saturating_add(p.free_bytes));
    if free < out.used_bytes.saturating_mul(2) {
        return Err(PoolOutError::NotAllowed("no_room"));
    }
    Ok(())
}

/// A plan's view in the layout `shape`, with the lake's `live` pools.
fn plan_view(plan: &PoolPlan, shape: &LakeLayout, live: &[PoolState]) -> LakePoolView {
    let waiting = shape.waiting.iter().find(|(n, _)| *n == plan.name);
    let phase = match (waiting, plan.removed, plan.decommissioning) {
        (_, Some(_), _) => PoolPhase::Removed,
        (Some((_, why)), _, _) => PoolPhase::Waiting(why.clone()),
        (None, None, Some(_)) => PoolPhase::Decommissioning,
        (None, None, None) => PoolPhase::Formed,
    };
    let in_lake = plan.removed.is_none() && plan.formed.is_some();
    LakePoolView {
        name: plan.name.clone(),
        nodes: plan.nodes.clone(),
        drives: plan.formed.map(|f| f.drives),
        phase,
        formed_at: plan.formed.map(|f| f.at),
        decommission_started_at: plan.decommissioning,
        removed_at: plan.removed,
        live: in_lake.then(|| find_live(live, &plan.nodes)).flatten(),
    }
}

/// The pool of the lake whose nodes are `nodes`, in any order.
pub(super) fn find_live(live: &[PoolState], nodes: &[String]) -> Option<PoolState> {
    let mut wanted = nodes.to_vec();
    wanted.sort();
    live.iter()
        .find(|p| {
            let mut have = p.nodes.clone();
            have.sort();
            have == wanted
        })
        .cloned()
}

pub(super) fn backend(e: MachinesError) -> PoolOutError {
    match e {
        MachinesError::Backend(e) => PoolOutError::Backend(e),
        other => PoolOutError::Backend(format!("{other:?}")),
    }
}

#[cfg(test)]
mod room_tests {
    use super::*;
    use proptest::prelude::*;

    fn pool(index: u32, free: u64, used: u64) -> PoolState {
        PoolState {
            index,
            nodes: vec![format!("lake-p{index}")],
            drives: 4,
            total_bytes: free.saturating_add(used),
            free_bytes: free,
            used_bytes: used,
            decommission: Decommission::None,
            progress: None,
        }
    }

    proptest! {
        /// The other pools' free bytes, however large (the lake reports
        /// them), add up without overflowing: no panic, and the answer is
        /// the one of the exact (u128) sum.
        #[test]
        fn free_space_adds_up_without_overflow(frees in prop::collection::vec(any::<u64>(), 1..5), used in any::<u64>()) {
            let mut pools = vec![pool(0, 0, used)];
            pools.extend(frees.iter().enumerate().map(|(i, f)| pool(i as u32 + 1, *f, 0)));
            let exact: u128 = frees.iter().map(|f| u128::from(*f)).sum();
            let room = exact >= u128::from(used.saturating_mul(2));
            let got = room_to_take_out(&pools, &["lake-p0".to_string()]);
            prop_assert_eq!(got.is_ok(), room);
        }
    }
}
