//! The lake's move into pools, driven (core decision 0110): one step at
//! each call of [`MachinesService::drive_lake_move`] (the server calls it
//! every few seconds), each step safe to take again:
//!
//! - planned: once the target pool formed and its adapter answers, the
//!   source's adapter starts the site replication (`PUT /move/replication`);
//! - replicating: the replication is asked again (a no-op while it runs),
//!   both inventories compared; once every bucket of the source has the
//!   same objects and bytes on the target, writes pause (frozen);
//! - frozen: after [`FREEZE_GRACE`] (writes under way end), compared again
//!   until equal; every table's current metadata present on the target;
//!   the replication removed; the target settled (tables registered at the
//!   source's metadata, the buckets' rules); then `qd-lake` is the pool's
//!   (switched). Not equal within [`FREEZE_LIMIT`]: writes go on
//!   (replicating again) and the reason is kept;
//! - switched: done once every source machine is retired.

use std::sync::Arc;
use std::time::Duration;

use auth_gateway::{Lake, LakeMove, MoveState};

use crate::lake::{LakeAdmin, LakeError, MoveInventory, MoveKeys, MoveSettle};

use super::lake_move::move_sources;
use super::MachinesService;

/// How long writes under way get to end once paused.
pub const FREEZE_GRACE: Duration = Duration::from_secs(10);
/// How long writes stay paused at most.
pub const FREEZE_LIMIT: Duration = Duration::from_secs(15 * 60);

/// What a step found.
enum Step {
    /// Stay, with what to show.
    Stay(String),
    /// Go to `state`, with what to show.
    Go(MoveState, String),
}

impl MachinesService {
    /// The move's next step, if one is under way. A failure is kept on the
    /// move (shown in Settings → Lake) and the step is taken again next
    /// time.
    pub async fn drive_lake_move(&self) -> Result<(), String> {
        let Some(store) = &self.lake_moves else {
            return Ok(());
        };
        if let Err(e) = self.drive_pool_handover().await {
            tracing::warn!(error = %e, "a lake pool leaving: not read");
        }
        if let Err(e) = self.drive_pool_reload().await {
            tracing::warn!(error = %e, "the lake's pools: not reloaded, asked again");
        }
        let Some(mut m) = store.latest().await.map_err(|e| e.to_string())? else {
            return Ok(());
        };
        if m.state == MoveState::Done {
            return Ok(());
        }
        let from = m.state;
        let step = match from {
            MoveState::Planned => self.move_planned(&m).await,
            MoveState::Replicating => self.move_replicating().await,
            MoveState::Frozen => self.move_frozen(&m).await,
            MoveState::Switched => self.move_switched().await,
            MoveState::Done | MoveState::Aborted => return Ok(()),
        };
        let now = self.clock.now();
        m.updated_at = now;
        match step {
            Ok(Step::Stay(progress)) => {
                if m.progress.as_deref() == Some(progress.as_str()) && m.error.is_none() {
                    return Ok(());
                }
                m.progress = Some(progress);
                m.error = None;
            }
            Ok(Step::Go(to, progress)) => {
                m.state = to;
                m.progress = Some(progress);
                m.error = None;
                match to {
                    MoveState::Frozen => m.frozen_at = Some(now),
                    MoveState::Replicating => m.frozen_at = None,
                    MoveState::Switched => m.switched_at = Some(now),
                    _ => {}
                }
                tracing::info!(pool = %m.pool, from = from.as_str(), to = to.as_str(),
                    progress = m.progress.as_deref().unwrap_or(""), "the lake's move: a step");
            }
            Err(e) => {
                tracing::warn!(pool = %m.pool, state = from.as_str(), error = %e,
                    "the lake's move: a step failed, taken again");
                m.error = Some(e);
            }
        }
        store.save(&m, from).await.map_err(|e| e.to_string())?;
        self.forget_move_gate();
        Ok(())
    }

    async fn move_planned(&self, m: &LakeMove) -> Result<Step, String> {
        let all = self.registry.list().await.map_err(|e| e.to_string())?;
        let shape = self.lake_layout(&all).await.map_err(|e| format!("{e:?}"))?;
        if !shape.pools.iter().any(|p| p.name == m.pool) {
            let why = shape.waiting.iter().find(|(n, _)| *n == m.pool);
            let why = why.map(|(_, w)| super::waiting_text(w));
            return Ok(Step::Stay(format!(
                "waiting for the pool: {}",
                why.unwrap_or_else(|| "not planned".into())
            )));
        }
        // The target's RustFS starts at its nodes' next round (a minute).
        self.move_inventory_of_target().await?;
        let source = self.move_source().await.map_err(|e| e.to_string())?;
        source
            .move_replication(true)
            .await
            .map_err(|e| e.to_string())?;
        Ok(Step::Go(
            MoveState::Replicating,
            "the replication started".into(),
        ))
    }

    async fn move_replicating(&self) -> Result<Step, String> {
        let source = self.move_source().await.map_err(|e| e.to_string())?;
        source
            .move_replication(true)
            .await
            .map_err(|e| e.to_string())?;
        let (s, t) = self.move_inventories().await?;
        match behind(&s, &t) {
            None => Ok(Step::Go(MoveState::Frozen, "in sync: writes paused".into())),
            Some(behind) => Ok(Step::Stay(behind)),
        }
    }

    async fn move_frozen(&self, m: &LakeMove) -> Result<Step, String> {
        let now = self.clock.now();
        let frozen_for = m
            .frozen_at
            .and_then(|at| now.duration_since(at).ok())
            .unwrap_or_default();
        if frozen_for < FREEZE_GRACE {
            return Ok(Step::Stay(
                "writes paused: waiting for those under way".into(),
            ));
        }
        let (s, t) = self.move_inventories().await?;
        if let Some(behind) = behind(&s, &t) {
            if frozen_for > FREEZE_LIMIT {
                return Ok(Step::Go(
                    MoveState::Replicating,
                    format!("not in sync while writes paused; writes go on: {behind}"),
                ));
            }
            return Ok(Step::Stay(format!("writes paused: {behind}")));
        }
        let target = self.move_target().await?;
        let keys = MoveKeys {
            keys: s
                .tables
                .iter()
                .filter_map(|t| t.location.strip_prefix("s3://").map(str::to_string))
                .collect(),
        };
        let missing = target
            .move_present(&keys)
            .await
            .map_err(|e| e.to_string())?;
        if !missing.keys.is_empty() {
            return Ok(Step::Stay(format!(
                "writes paused: {} tables' metadata not on the pool yet",
                missing.keys.len()
            )));
        }
        let source = self.move_source().await.map_err(|e| e.to_string())?;
        source
            .move_replication(false)
            .await
            .map_err(|e| e.to_string())?;
        let settle = MoveSettle {
            buckets: s.buckets.clone(),
            tables: s.tables.clone(),
        };
        let settled = target
            .move_settle(&settle)
            .await
            .map_err(|e| e.to_string())?;
        if !settled.failed.is_empty() {
            return Err(format!(
                "{} tables not registered on the pool: {}",
                settled.failed.len(),
                settled.failed.join("; ")
            ));
        }
        Ok(Step::Go(
            MoveState::Switched,
            format!(
                "{} tables registered, {} bucket rules applied: qd-lake is the pool's",
                settled.registered,
                settled.applied.len()
            ),
        ))
    }

    async fn move_switched(&self) -> Result<Step, String> {
        let all = self.registry.list().await.map_err(|e| e.to_string())?;
        let left: Vec<String> = move_sources(&all).map(|m| m.name.clone()).collect();
        if left.is_empty() {
            return Ok(Step::Go(
                MoveState::Done,
                "the source's machines are retired".into(),
            ));
        }
        Ok(Step::Stay(format!(
            "retire the source's machines: {}",
            left.join(", ")
        )))
    }

    /// The source's adapter: the main lake's, where it answers now.
    pub(super) async fn move_source(&self) -> Result<Arc<dyn LakeAdmin>, LakeError> {
        let api = self
            .lake_api
            .as_ref()
            .ok_or_else(|| LakeError::Unavailable("no lake adapter here".into()))?;
        let endpoint = self.main_lake_endpoint().await;
        let endpoint = endpoint.map_err(|e| LakeError::Unavailable(e.to_string()))?;
        let endpoint =
            endpoint.ok_or_else(|| LakeError::Unavailable("no main lake machine".into()))?;
        Ok(api.for_lake(&Lake::main(), &endpoint))
    }

    /// The target's adapter: on the first of its nodes that answers.
    async fn move_target(&self) -> Result<Arc<dyn LakeAdmin>, String> {
        Ok(self.move_inventory_of_target().await?.0)
    }

    async fn move_inventory_of_target(
        &self,
    ) -> Result<(Arc<dyn LakeAdmin>, MoveInventory), String> {
        let api = self.lake_api.as_ref().ok_or("no lake adapter here")?;
        let store = self.lake_moves.as_ref().ok_or("no moves here")?;
        let m = store.latest().await.map_err(|e| e.to_string())?;
        let pool = m.map(|m| m.pool).ok_or("no move")?;
        let plans = self.pool_plans().await.map_err(|e| format!("{e:?}"))?;
        let nodes = plans
            .into_iter()
            .find(|p| p.name == pool)
            .map(|p| p.nodes)
            .ok_or("the move's pool is not planned")?;
        let mut last = String::from("no node");
        for node in &nodes {
            let admin = api.on_machine(node);
            match admin.move_inventory().await {
                Ok(inventory) => return Ok((admin, inventory)),
                Err(e) => last = format!("{node}: {e}"),
            }
        }
        Err(format!("the pool's adapters: {last}"))
    }

    async fn move_inventories(&self) -> Result<(MoveInventory, MoveInventory), String> {
        let source = self.move_source().await.map_err(|e| e.to_string())?;
        let s = source.move_inventory().await.map_err(|e| e.to_string())?;
        let (_, t) = self.move_inventory_of_target().await?;
        Ok((s, t))
    }
}

/// The source's buckets the target does not have equal, said; `None` when
/// every one is.
fn behind(source: &MoveInventory, target: &MoveInventory) -> Option<String> {
    let mut out = Vec::new();
    for b in &source.buckets {
        let there = target.buckets.iter().find(|t| t.name == b.name);
        let (objects, bytes) = there.map_or((0, 0), |t| (t.objects, t.bytes));
        if (objects, bytes) != (b.objects, b.bytes) {
            out.push(format!(
                "{} {objects}/{} objects, {bytes}/{} bytes",
                b.name, b.objects, b.bytes
            ));
        }
    }
    (!out.is_empty()).then(|| format!("copying: {}", out.join("; ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lake::BucketInventory;

    fn inv(buckets: &[(&str, u64, u64)]) -> MoveInventory {
        MoveInventory {
            buckets: buckets
                .iter()
                .map(|(n, o, b)| BucketInventory {
                    name: n.to_string(),
                    objects: *o,
                    bytes: *b,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn every_bucket_of_the_source_must_be_equal_on_the_target() {
        let s = inv(&[("qd-lake", 10, 100), ("qd-store-core-backups", 2, 20)]);
        assert_eq!(behind(&s, &s.clone()), None);
        let t = inv(&[("qd-lake", 9, 90)]);
        let said = behind(&s, &t).unwrap();
        assert!(said.contains("qd-lake 9/10 objects"), "{said}");
        assert!(said.contains("qd-store-core-backups 0/2"), "{said}");
        // A bucket only on the target does not hold it back.
        let t = inv(&[
            ("qd-lake", 10, 100),
            ("qd-store-core-backups", 2, 20),
            ("x", 1, 1),
        ]);
        assert_eq!(behind(&s, &t), None);
    }
}
