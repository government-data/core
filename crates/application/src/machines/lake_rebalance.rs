//! A rebalance across the lake's pools (core decision 0110), from Settings
//! → Lake: RustFS moves objects from the fuller pools until each holds the
//! lake's mean share, through the adapter (`lake-admin/1`
//! `/rebalance/start|status|stop`). Started only once the lake moved into
//! pools, with two pools or more whose used shares differ by more than
//! [`REBALANCE_THRESHOLD`], and never while a pool decommissions. Audited
//! as `lake:rebalance:<what>` on `lake/pools`. Every pool of the lake is
//! listed with its machines and space whether or not one ever ran, with
//! what the rebalance says of it when one did.

use auth_gateway::PoolPlan;
use domain::{AdminId, AuditEventType, NewActionAudit};

use crate::lake::{Decommission, PoolState, Rebalance, RebalancePool};

use super::lake_pool_out::{backend, find_live};
use super::{MachinesService, Origin, PoolOutError};

/// How far apart, in share of their space used, two pools are before a
/// rebalance is offered: 10 points (RustFS moves a few objects back and
/// forth even between even pools).
pub const REBALANCE_THRESHOLD: f64 = 0.10;

/// The rebalance as Settings → Lake shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct RebalanceView {
    /// Whether one was ever started, and runs now.
    pub started: bool,
    pub running: bool,
    /// The largest difference between two serving pools' used shares.
    pub spread: f64,
    /// Whether a start would be taken now, or why not.
    pub refusal: Option<&'static str>,
    /// Every pool of the lake, in the lake's order.
    pub pools: Vec<RebalancePoolView>,
}

/// One pool of the lake as the rebalance card shows it: its machines and
/// space (as `GET /lake/pools` reads them), with the rebalance's word on
/// it once one was started.
#[derive(Debug, Clone, PartialEq)]
pub struct RebalancePoolView {
    pub index: u32,
    /// Its plan's name, when one has these nodes.
    pub name: Option<String>,
    pub nodes: Vec<String>,
    pub total_bytes: u64,
    pub used_bytes: u64,
    /// Share of the pool used, 0 to 1.
    pub used: f64,
    pub decommission: Decommission,
    /// What the rebalance says of it; `None` before one was started.
    pub rebalance: Option<RebalancePool>,
}

/// The view of the lake `live` (named by `plans`) with `rebalance`.
pub(super) fn view(live: &[PoolState], plans: &[PoolPlan], rebalance: Rebalance) -> RebalanceView {
    let mut ordered: Vec<&PoolState> = live.iter().collect();
    ordered.sort_by_key(|p| p.index);
    let pools = ordered
        .into_iter()
        .map(|p| {
            let name = plans
                .iter()
                .filter(|plan| plan.removed.is_none())
                .find(|plan| find_live(std::slice::from_ref(p), &plan.nodes).is_some())
                .map(|plan| plan.name.clone());
            let said = rebalance.pools.iter().find(|r| r.index == p.index).cloned();
            RebalancePoolView {
                index: p.index,
                name,
                nodes: p.nodes.clone(),
                total_bytes: p.total_bytes,
                used_bytes: p.used_bytes,
                used: share(p),
                decommission: p.decommission,
                rebalance: said,
            }
        })
        .collect();
    RebalanceView {
        started: rebalance.started,
        running: rebalance.running,
        spread: spread(live),
        refusal: refusal(live, &rebalance),
        pools,
    }
}

fn share(p: &PoolState) -> f64 {
    if p.total_bytes == 0 {
        return 0.0;
    }
    p.used_bytes as f64 / p.total_bytes as f64
}

/// The spread of the serving pools' used shares (0 with fewer than two).
pub fn spread(pools: &[PoolState]) -> f64 {
    let shares: Vec<f64> = pools
        .iter()
        .filter(|p| p.decommission == Decommission::None && p.total_bytes > 0)
        .map(share)
        .collect();
    if shares.len() < 2 {
        return 0.0;
    }
    let max = shares.iter().copied().fold(f64::MIN, f64::max);
    let min = shares.iter().copied().fold(f64::MAX, f64::min);
    max - min
}

/// Why a rebalance is not started for `pools` with `rebalance` now.
fn refusal(pools: &[PoolState], rebalance: &Rebalance) -> Option<&'static str> {
    if rebalance.running {
        return Some("running");
    }
    if pools
        .iter()
        .any(|p| p.decommission == Decommission::Running)
    {
        return Some("decommissioning");
    }
    let serving = pools
        .iter()
        .filter(|p| p.decommission == Decommission::None)
        .count();
    if serving < 2 {
        return Some("one_pool");
    }
    (spread(pools) <= REBALANCE_THRESHOLD).then_some("even")
}

impl MachinesService {
    /// The rebalance now, with whether one may start.
    pub async fn lake_rebalance(&self) -> Result<RebalanceView, PoolOutError> {
        if !self.lake_move_stage().await?.moved() {
            return Err(PoolOutError::NotAllowed("not_moved"));
        }
        let admin = self.reached_adapter().await?;
        let pools = admin.pools_state().await.map_err(PoolOutError::Lake)?;
        let rebalance = admin.rebalance(None).await.map_err(PoolOutError::Lake)?;
        let plans = self.pool_plans().await.map_err(backend)?;
        Ok(view(&pools.pools, &plans, rebalance))
    }

    /// Starts a rebalance (`true`) or asks it to stop (`false`).
    pub async fn set_lake_rebalance(
        &self,
        start: bool,
        by: &AdminId,
        origin: &Origin,
    ) -> Result<RebalanceView, PoolOutError> {
        let now = self.lake_rebalance().await?;
        if start {
            if let Some(why) = now.refusal {
                return Err(PoolOutError::NotAllowed(why));
            }
        } else if !now.running {
            return Ok(now);
        }
        let admin = self.reached_adapter().await?;
        let done = admin
            .rebalance(Some(start))
            .await
            .map_err(PoolOutError::Lake)?;
        let what = if start { "started" } else { "stopped" };
        let event = NewActionAudit {
            event_type: AuditEventType::ResourceChanged,
            admin_id: Some(by.clone()),
            service_account: None,
            job_id: None,
            action: format!("lake:rebalance:{what}"),
            resource: "lake/pools".into(),
            ip: origin.ip.clone(),
            user_agent: origin.user_agent.clone(),
            occurred_at: self.clock.now(),
        };
        self.record(event).await?;
        tracing::info!(spread = now.spread, "the lake's rebalance {what}");
        self.notice_rebalance_set(start, &done).await;
        let live = admin.pools_state().await.map_err(PoolOutError::Lake)?;
        let plans = self.pool_plans().await.map_err(backend)?;
        Ok(view(&live.pools, &plans, done))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(index: u32, used: u64, decommission: Decommission) -> PoolState {
        PoolState {
            index,
            nodes: vec![format!("n{index}")],
            drives: 4,
            total_bytes: 100,
            free_bytes: 100 - used,
            used_bytes: used,
            decommission,
            progress: None,
        }
    }

    #[test]
    fn a_rebalance_waits_for_pools_apart_and_no_decommission() {
        let idle = Rebalance::default();
        let apart = [
            pool(0, 70, Decommission::None),
            pool(1, 10, Decommission::None),
        ];
        assert!((spread(&apart) - 0.6).abs() < 1e-9);
        assert_eq!(refusal(&apart, &idle), None);
        let even = [
            pool(0, 40, Decommission::None),
            pool(1, 35, Decommission::None),
        ];
        assert_eq!(refusal(&even, &idle), Some("even"));
        assert_eq!(refusal(&apart[..1], &idle), Some("one_pool"));
        let out = [
            pool(0, 70, Decommission::None),
            pool(1, 10, Decommission::Running),
        ];
        assert_eq!(refusal(&out, &idle), Some("decommissioning"));
        let running = Rebalance {
            started: true,
            running: true,
            pools: Vec::new(),
        };
        assert_eq!(refusal(&apart, &running), Some("running"));
    }
}
