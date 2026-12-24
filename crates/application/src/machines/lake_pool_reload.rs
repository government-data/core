//! The lake's pools taken live (core decision 0110, amended for RustFS
//! 1.1.0): a pool added, or one leaving once its decommission is complete,
//! reaches the running RustFS nodes through its pool hot reload, asked of
//! the main lake's adapter (`POST /lake-admin/v1/pools/reload`), which
//! enters RustFS's pool maintenance, waits for its preflight (every node of
//! the new list up and agreeing) and commits it; RustFS writes the new list
//! into every node's own configuration file. No running node restarts: the
//! node agent writes the pools into a file that is not part of the module's
//! fingerprint (`lake/pools`), which a node reads when it starts later.
//!
//! An added pool's nodes start with the whole list once the pool formed and
//! wait (RustFS's standby) until the reload takes them in;
//! [`MachinesService::drive_pool_reload`] asks for it at each call while the
//! lake runs other pools than the layout's, a step safe to take again.

use auth_gateway::{HandoverState, LakeLayout};

use crate::lake::{LakeAdmin, PoolSpec, PoolState, PoolsReload, PoolsReloaded, ReloadState};

use super::MachinesService;

impl MachinesService {
    /// Once the lake moved into pools and no pool is leaving: when the pools
    /// RustFS runs are not the layout's, the adapter is asked to take the
    /// layout's live. Nothing to do otherwise.
    pub async fn drive_pool_reload(&self) -> Result<(), String> {
        if self.lake_moves.is_none() || self.pool_plans.is_none() {
            return Ok(());
        }
        if !self
            .lake_move_stage()
            .await
            .map_err(|e| e.to_string())?
            .moved()
        {
            return Ok(());
        }
        if let Some(h) = self.lake_pool_leaving().await.map_err(|e| e.to_string())? {
            if h.state != HandoverState::Settled {
                // The leaving pool's steps reload the lake themselves.
                return Ok(());
            }
        }
        let all = self.registry.list().await.map_err(|e| e.to_string())?;
        let layout = self.lake_layout(&all).await.map_err(|e| format!("{e:?}"))?;
        if layout.pools.is_empty() {
            return Ok(());
        }
        let admin = self.reached_adapter().await.map_err(|e| format!("{e:?}"))?;
        let live = admin.pools_state().await.map_err(|e| e.to_string())?;
        if same_pools(&live.pools, &layout) {
            return Ok(());
        }
        let reloaded = reload(admin.as_ref(), &layout, None).await?;
        log_reload(&reloaded, "the lake's pools");
        Ok(())
    }
}

/// Asks the adapter to run the layout's pools, without `leaving` when
/// given.
pub(super) async fn reload(
    admin: &dyn LakeAdmin,
    layout: &LakeLayout,
    leaving: Option<&str>,
) -> Result<PoolsReloaded, String> {
    let pools = PoolsReload {
        pools: layout
            .pools
            .iter()
            .filter(|p| Some(p.name.as_str()) != leaving)
            .map(|p| PoolSpec {
                nodes: p.nodes.clone(),
                drives: u32::from(p.drives),
            })
            .collect(),
    };
    admin.reload_pools(&pools).await.map_err(|e| e.to_string())
}

pub(super) fn log_reload(r: &PoolsReloaded, what: &str) {
    let detail = r.detail.as_deref().unwrap_or_default();
    match r.state {
        ReloadState::Reloaded => {
            tracing::info!(%detail, "{what}: RustFS took the new pools live");
        }
        ReloadState::Waiting => {
            tracing::info!(%detail, "{what}: RustFS's pool reload waits");
        }
        ReloadState::Current => {}
    }
}

/// Whether the lake runs the layout's pools, each with the same nodes, in
/// order.
pub(super) fn same_pools(live: &[PoolState], layout: &LakeLayout) -> bool {
    let mut running: Vec<&PoolState> = live.iter().collect();
    running.sort_by_key(|p| p.index);
    running.len() == layout.pools.len()
        && running
            .iter()
            .zip(&layout.pools)
            .all(|(have, want)| have.nodes == want.nodes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use auth_gateway::LayoutPool;

    fn live(index: u32, nodes: &[&str]) -> PoolState {
        serde_json::from_value(serde_json::json!({
            "index": index, "nodes": nodes, "drives": 4,
            "total_bytes": 0, "free_bytes": 0, "used_bytes": 0,
            "decommission": "none",
        }))
        .unwrap()
    }

    fn layout(pools: &[(&str, &[&str])]) -> LakeLayout {
        LakeLayout {
            pools: pools
                .iter()
                .map(|(name, nodes)| LayoutPool {
                    name: (*name).into(),
                    nodes: nodes.iter().map(|n| (*n).into()).collect(),
                    drives: 1,
                })
                .collect(),
            ..LakeLayout::default()
        }
    }

    const P1: &[&str] = &["lake-p1", "lake-p2", "lake-p3", "lake-p4"];
    const Q1: &[&str] = &["lake-q1", "lake-q2", "lake-q3", "lake-q4"];

    #[test]
    fn the_lake_runs_the_layouts_pools_only_with_the_same_nodes_in_order() {
        let one = layout(&[("pool-1", P1)]);
        let two = layout(&[("pool-1", P1), ("pool-2", Q1)]);
        assert!(same_pools(&[live(0, P1)], &one));
        assert!(!same_pools(&[live(0, P1)], &two), "a pool added");
        assert!(same_pools(&[live(1, Q1), live(0, P1)], &two));
        assert!(!same_pools(&[live(0, Q1), live(1, P1)], &two), "order");
        assert!(
            !same_pools(&[live(0, P1), live(1, Q1)], &one),
            "a pool left"
        );
    }
}
