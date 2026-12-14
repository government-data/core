//! The lake's rollback point for an update (the user's ruling of
//! 2026-12-13): when another lake machine holds an up-to-date copy of the
//! lake, the update agent does not have the lake dumped; it asks for that
//! copy to be kept apart (disconnected, its promoter off) while the update
//! runs. After the update (updated, or gone back on the same database) the
//! copy is released: it reconnects and catches up. When the update is
//! restored from its backup, the copy takes the lake back: the machine
//! holding it steps down, the copy is promoted, and the machine that held
//! the lake rejoins discarding its writes since (a resync of the blocks
//! changed, DRBD's bitmaps). Each step is the next node's report moving
//! it on ([`MachinesService::follow_lake_rollback`]); the nodes do the
//! work themselves (`qd-lake-drbd apply --rollback …`).
//!
//! Without such a copy the agent dumps the lake as before ([`RollbackPath::Dump`]).
//! Every change is audited `lake:drbd:rollback-<what>` on
//! `machine/<name>`, by no person (the update agent asked).

use auth_gateway::{
    reported_apart, reported_connected_to, reported_mounted, reported_role, DrbdNode,
    DrbdNodeState, DrbdRollback, Machine,
};
use domain::{AuditEventType, NewActionAudit, RepositoryError};

use super::lake_drbd_rollback_point::{
    fresh, kept, machine_name, rollback_candidate, standing, RollbackAction, RollbackPath,
};
use super::MachinesService;

impl MachinesService {
    /// How the lake would be kept for an update now; a read.
    pub async fn lake_rollback_point_now(&self) -> Result<RollbackPath, RepositoryError> {
        if !self.lake_runs_drbd().await? {
            return Ok(RollbackPath::None);
        }
        let all = self.registry.list().await?;
        let nodes = self.lake_drbd_nodes().await?;
        // An update under way already keeps a copy apart (its backup step
        // asked again after a restart): that copy is the point.
        if let Some(n) = nodes
            .iter()
            .find(|n| n.rollback.is_some_and(DrbdRollback::kept_apart))
        {
            let state = match n.rollback {
                Some(DrbdRollback::Aside) => "asked",
                _ => "apart",
            };
            return Ok(RollbackPath::Replica {
                machine: machine_name(&all, n),
                state,
            });
        }
        Ok(match rollback_candidate(&nodes, &all, self.clock.now()) {
            Ok(n) => RollbackPath::Replica {
                machine: machine_name(&all, n),
                state: "candidate",
            },
            Err(why) => RollbackPath::Dump(why),
        })
    }

    /// Do `action` for the update `id`, and say where it stands.
    pub async fn lake_rollback(
        &self,
        id: &str,
        action: RollbackAction,
    ) -> Result<RollbackPath, RepositoryError> {
        let Some(store) = &self.lake_drbd else {
            return Ok(RollbackPath::None);
        };
        let all = self.registry.list().await?;
        let nodes = store.nodes().await?;
        let mine: Vec<&DrbdNode> = nodes
            .iter()
            .filter(|n| n.rollback_for.as_deref() == Some(id))
            .collect();
        match action {
            RollbackAction::Read => {}
            RollbackAction::SetAside if mine.is_empty() => {
                return self.set_aside(id, &nodes, &all).await;
            }
            RollbackAction::SetAside => {}
            RollbackAction::Release => {
                for n in mine
                    .iter()
                    .filter(|n| n.rollback.is_some_and(DrbdRollback::kept_apart))
                {
                    store.set_rollback(&n.machine_id, None).await?;
                    self.audit_rollback("released", &machine_name(&all, n))
                        .await;
                }
            }
            RollbackAction::Revert => self.revert(id, &mine, &nodes, &all).await?,
        }
        let nodes = store.nodes().await?;
        Ok(standing(id, &nodes, &all, self.clock.now()))
    }

    async fn set_aside(
        &self,
        id: &str,
        nodes: &[DrbdNode],
        all: &[Machine],
    ) -> Result<RollbackPath, RepositoryError> {
        let Some(store) = &self.lake_drbd else {
            return Ok(RollbackPath::None);
        };
        if !self.lake_runs_drbd().await? {
            return Ok(RollbackPath::None);
        }
        // A copy left apart by an update that never ended (its agent
        // replaced, its state lost) goes back first; a revert under way is
        // left to finish.
        if nodes
            .iter()
            .any(|n| matches!(n.rollback, Some(r) if !r.kept_apart()))
        {
            return Ok(RollbackPath::Dump(
                "the lake is still being put back for an earlier update".into(),
            ));
        }
        for n in nodes.iter().filter(|n| n.rollback.is_some()) {
            store.set_rollback(&n.machine_id, None).await?;
        }
        let candidate = match rollback_candidate(nodes, all, self.clock.now()) {
            Ok(n) => n,
            Err(why) => return Ok(RollbackPath::Dump(why)),
        };
        store
            .set_rollback(&candidate.machine_id, Some((DrbdRollback::Aside, id)))
            .await?;
        let machine = machine_name(all, candidate);
        tracing::info!(%machine, update = id, "the lake's copy on this machine is kept apart for an update");
        self.audit_rollback("aside", &machine).await;
        Ok(RollbackPath::Replica {
            machine,
            state: "asked",
        })
    }

    async fn revert(
        &self,
        id: &str,
        mine: &[&DrbdNode],
        nodes: &[DrbdNode],
        all: &[Machine],
    ) -> Result<(), RepositoryError> {
        let Some(store) = &self.lake_drbd else {
            return Ok(());
        };
        let Some(copy) = mine
            .iter()
            .find(|n| n.rollback == Some(DrbdRollback::Apart))
        else {
            return Ok(());
        };
        let now = self.clock.now();
        if !copy.fresh_report(now).is_some_and(kept) {
            return Ok(());
        }
        let reported = fresh(nodes, now);
        let holder = reported
            .iter()
            .find(|(n, r)| n.machine_id != copy.machine_id && reported_role(r) == Some("Primary"))
            .map(|(n, _)| *n);
        // No machine says it holds the lake: believed only when every
        // other lake machine said so lately. One not heard from (a core
        // just started on its restored database has only old reports) may
        // still hold it: the copy taking it then would make two holders.
        // Asked again, it is decided once they have reported.
        let silent = nodes.iter().any(|n| {
            n.machine_id != copy.machine_id
                && n.state == DrbdNodeState::Active
                && !reported.iter().any(|(r, _)| r.machine_id == n.machine_id)
        });
        if holder.is_none() && silent {
            return Ok(());
        }
        let copy_name = machine_name(all, copy);
        match holder {
            // It steps down first; the copy takes the lake once it has.
            Some(h) => {
                store
                    .set_rollback(&h.machine_id, Some((DrbdRollback::StepDown, id)))
                    .await?;
            }
            // No machine says it holds the lake: the copy takes it now; the
            // others rejoin from it once it holds it.
            None => {
                store
                    .set_rollback(&copy.machine_id, Some((DrbdRollback::Take, id)))
                    .await?;
            }
        }
        tracing::warn!(machine = %copy_name, update = id, "the update is restored: the lake's copy kept apart takes the lake back");
        self.audit_rollback("revert", &copy_name).await;
        Ok(())
    }

    /// Move an update's rollback point on from `machine`'s report: a copy
    /// asked apart is apart once disconnected; the machine stepping down
    /// hands the lake to the copy once it no longer holds it; the copy
    /// holding the lake lets the old holder rejoin; the old holder
    /// connected to the copy ends it.
    pub(super) async fn follow_lake_rollback(
        &self,
        node: &DrbdNode,
        report: &serde_json::Value,
    ) -> Result<(), RepositoryError> {
        let (Some(store), Some(part), Some(id)) =
            (&self.lake_drbd, node.rollback, node.rollback_for.as_deref())
        else {
            return Ok(());
        };
        let nodes = store.nodes().await?;
        let all = self.registry.list().await?;
        let other = |want: &[DrbdRollback]| {
            nodes.iter().find(|n| {
                n.machine_id != node.machine_id
                    && n.rollback_for.as_deref() == Some(id)
                    && n.rollback.is_some_and(|r| want.contains(&r))
            })
        };
        match part {
            DrbdRollback::Aside if reported_apart(report) && kept(report) => {
                store
                    .set_rollback(&node.machine_id, Some((DrbdRollback::Apart, id)))
                    .await?;
            }
            DrbdRollback::StepDown => {
                let copy = other(&[DrbdRollback::Apart]);
                let down = reported_role(report) != Some("Primary") && !reported_mounted(report);
                if let (Some(copy), true) = (copy, down) {
                    let apart = !reported_connected_to(report, &machine_name(&all, copy));
                    if apart {
                        store
                            .set_rollback(&copy.machine_id, Some((DrbdRollback::Take, id)))
                            .await?;
                    }
                }
            }
            // Every other copy took the update's writes from the old holder:
            // each rejoins from the copy, discarding them.
            DrbdRollback::Take
                if reported_role(report) == Some("Primary") && reported_mounted(report) =>
            {
                for n in nodes.iter().filter(|n| {
                    n.machine_id != node.machine_id
                        && n.state == DrbdNodeState::Active
                        && (n.rollback.is_none()
                            || (n.rollback_for.as_deref() == Some(id)
                                && n.rollback == Some(DrbdRollback::StepDown)))
                }) {
                    store
                        .set_rollback(&n.machine_id, Some((DrbdRollback::Rejoin, id)))
                        .await?;
                }
            }
            DrbdRollback::Rejoin => {
                if let Some(copy) = other(&[DrbdRollback::Take]) {
                    if reported_connected_to(report, &machine_name(&all, copy)) {
                        store.set_rollback(&node.machine_id, None).await?;
                        let rejoining = nodes.iter().any(|n| {
                            n.machine_id != node.machine_id
                                && n.rollback_for.as_deref() == Some(id)
                                && n.rollback == Some(DrbdRollback::Rejoin)
                        });
                        if !rejoining {
                            store.set_rollback(&copy.machine_id, None).await?;
                            tracing::info!(machine = %machine_name(&all, copy), update = id, "the lake is back on its copy kept apart");
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// `lake:drbd:rollback-<what>` on `machine/<name>`. Best effort.
    async fn audit_rollback(&self, what: &str, machine: &str) {
        let event = NewActionAudit {
            event_type: AuditEventType::ResourceChanged,
            admin_id: None,
            service_account: None,
            job_id: None,
            action: format!("lake:drbd:rollback-{what}"),
            resource: format!("machine/{machine}"),
            ip: String::new(),
            user_agent: Some("update agent".into()),
            occurred_at: self.clock.now(),
        };
        if let Err(e) = self.record(event).await {
            tracing::warn!(%machine, error = %e, "a lake rollback step could not be audited");
        }
    }
}
