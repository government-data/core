//! A pool leaving the lake of pools (core decision 0110). With RustFS
//! 1.0.7 a decommission did not move a table bucket's catalog (a hidden
//! prefix): once the pool left, every object of the bucket was refused
//! until the catalog was made again on the pools left. RustFS 1.1.0 moves
//! it (rustfs `tools/verify/rustfs_expand.sh`), but the steps stay: making
//! the catalog again is a no-op then, and a safeguard. A pool whose
//! decommission is complete leaves in steps, one at each call of
//! [`MachinesService::drive_pool_handover`], each safe to take again:
//!
//! - pausing: writes pause (the lake check refuses them but between the
//!   lake's own machines; the platform's lake jobs and the backups' copies
//!   wait); after [`FREEZE_GRACE`] the adapter's inventory gives every
//!   table's current metadata and the buckets' rules, kept; then RustFS
//!   takes the pools without it live (its pool hot reload, through the
//!   adapter: no node restarts) and the pool is removed from the layout
//!   (its machines then stop RustFS and wait to be retired);
//! - kept: once the lake says its pools without that one, the adapter
//!   makes the catalog again (`move/settle`: the table bucket enabled,
//!   each table registered at its kept metadata, the rules compared);
//!   then settled, and writes go on.

use auth_gateway::{HandoverState, PoolHandover};
use domain::RepositoryError;

use crate::lake::{MoveSettle, ReloadState};

use super::lake_pool_out::find_live;
use super::lake_pool_reload::{log_reload, reload};
use super::{MachinesService, FREEZE_GRACE};

impl MachinesService {
    /// The pool leaving the lake now, if any.
    pub async fn lake_pool_leaving(&self) -> Result<Option<PoolHandover>, RepositoryError> {
        match &self.lake_moves {
            Some(store) => store.handover().await,
            None => Ok(None),
        }
    }

    /// The leaving pool's next step, if one leaves. A failure is kept on
    /// it (shown in Settings → Lake) and the step is taken again next time.
    pub async fn drive_pool_handover(&self) -> Result<(), String> {
        let Some(store) = &self.lake_moves else {
            return Ok(());
        };
        let Some(mut h) = store.handover().await.map_err(|e| e.to_string())? else {
            return Ok(());
        };
        let from = h.state;
        let step = match from {
            HandoverState::Pausing => self.handover_pausing(&mut h).await,
            HandoverState::Kept => self.handover_kept(&h).await,
            HandoverState::Settled => return Ok(()),
        };
        h.updated_at = self.clock.now();
        match step {
            Ok(Some(to)) => {
                h.state = to;
                h.error = None;
                tracing::info!(pool = %h.pool, from = from.as_str(), to = to.as_str(),
                    "a lake pool leaving: a step");
            }
            Ok(None) if h.error.is_none() => return Ok(()),
            Ok(None) => h.error = None,
            Err(e) => {
                tracing::warn!(pool = %h.pool, state = from.as_str(), error = %e,
                    "a lake pool leaving: a step failed, taken again");
                h.error = Some(e);
            }
        }
        store
            .save_handover(&h, from)
            .await
            .map_err(|e| e.to_string())?;
        self.forget_move_gate();
        Ok(())
    }

    /// Writes paused: once those under way ended, the catalog is kept
    /// (once: kept before anything else), then the pool leaves.
    async fn handover_pausing(
        &self,
        h: &mut PoolHandover,
    ) -> Result<Option<HandoverState>, String> {
        let paused_for = self
            .clock
            .now()
            .duration_since(h.paused_at)
            .unwrap_or_default();
        if paused_for < FREEZE_GRACE {
            return Ok(None);
        }
        if h.settle.is_none() {
            let admin = self.reached_adapter().await.map_err(|e| format!("{e:?}"))?;
            let inventory = admin.move_inventory().await.map_err(|e| e.to_string())?;
            let settle = MoveSettle {
                buckets: inventory.buckets,
                tables: inventory.tables,
            };
            h.settle = Some(serde_json::to_string(&settle).map_err(|e| e.to_string())?);
            let store = self.lake_moves.as_ref().ok_or("no moves here")?;
            let kept = store.save_handover(h, HandoverState::Pausing).await;
            if !kept.map_err(|e| e.to_string())? {
                return Err("the pool's leaving changed meanwhile".into());
            }
            tracing::info!(pool = %h.pool, tables = settle.tables.len(),
                "a lake pool leaving: the catalog kept");
        }
        let all = self.registry.list().await.map_err(|e| e.to_string())?;
        let layout = self.lake_layout(&all).await.map_err(|e| format!("{e:?}"))?;
        if layout.pools.iter().any(|p| p.name == h.pool) {
            let admin = self.reached_adapter().await.map_err(|e| format!("{e:?}"))?;
            let reloaded = reload(admin.as_ref(), &layout, Some(&h.pool)).await?;
            log_reload(&reloaded, "a lake pool leaving");
            if reloaded.state == ReloadState::Waiting {
                return Ok(None);
            }
        }
        let plans = self.pool_plans.as_ref().ok_or("no pool plans here")?;
        let now = self.clock.now();
        if !plans
            .removed(&h.pool, now)
            .await
            .map_err(|e| e.to_string())?
        {
            let all = self.pool_plans().await.map_err(|e| format!("{e:?}"))?;
            let gone = all.iter().any(|p| p.name == h.pool && p.removed.is_some());
            if !gone {
                return Err(format!("the pool {} could not be removed", h.pool));
            }
        }
        Ok(Some(HandoverState::Kept))
    }

    /// The pool left: once the lake serves without it, the catalog is made
    /// again on the pools left.
    async fn handover_kept(&self, h: &PoolHandover) -> Result<Option<HandoverState>, String> {
        let admin = self.reached_adapter().await.map_err(|e| format!("{e:?}"))?;
        let state = admin.pools_state().await.map_err(|e| e.to_string())?;
        let plans = self.pool_plans().await.map_err(|e| format!("{e:?}"))?;
        let nodes = plans
            .iter()
            .find(|p| p.name == h.pool)
            .map(|p| p.nodes.clone())
            .unwrap_or_default();
        if find_live(&state.pools, &nodes).is_some() {
            // RustFS's reload is not seen yet.
            return Ok(None);
        }
        let settle: MoveSettle = serde_json::from_str(h.settle.as_deref().unwrap_or("{}"))
            .map_err(|e| format!("the kept catalog: {e}"))?;
        let settled = admin
            .move_settle(&settle)
            .await
            .map_err(|e| e.to_string())?;
        if !settled.failed.is_empty() {
            return Err(format!(
                "{} tables not registered again: {}",
                settled.failed.len(),
                settled.failed.join("; ")
            ));
        }
        tracing::info!(pool = %h.pool, tables = settled.registered,
            "a lake pool left: the catalog made again on the pools left, writes go on");
        Ok(Some(HandoverState::Settled))
    }
}
