//! The lake's long work in the bell (decision 0113, slice 3): a round
//! ([`MachinesService::lake_notices_round`], every
//! [`LAKE_NOTICES_EVERY`]) reads where the lake's operations are (layers
//! buckets, DRBD copies, the move into pools, pools added and taken out,
//! a rebalance) and writes each one's notification
//! ([`crate::notifications`]'s lake producers) only when it changed since
//! what this process wrote last. An operation's end is written only onto a
//! row kept `running`, so nothing old shows up. The lake's adapter is asked
//! only for what is under way: a layers bucket waiting for its catalogs, a
//! pool's decommission, a rebalance.
//!
//! A person's own act writes at once: a bucket marked for layers, a
//! rebalance started or stopped. Best effort: a write that failed is tried
//! again at the next round.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use auth_gateway::{layout, DrbdNodeState, HandoverState};
use domain::notifications::{NotificationChange, NotificationStore};

use crate::lake::{Decommission, Rebalance};
use crate::notifications::{
    copy_note, layers_note, move_note, pool_add_note, pool_out_note, rebalance_note, CopyState,
    LayersStep, MoveFacts, PoolOutStep, RebalanceFacts, LAKE_KEY_PREFIX,
};

use super::lake_pool_out::find_live;
use super::{reported_disk_state, reported_sync_percent, waiting_text, MachinesService};

/// How often the round looks.
pub const LAKE_NOTICES_EVERY: Duration = Duration::from_secs(15);

/// What this process wrote last per key.
#[derive(Default)]
pub(super) struct Sent(Mutex<HashMap<String, NotificationChange>>);

fn key_of(change: &NotificationChange) -> &str {
    match change {
        NotificationChange::Upsert(w) => w.key.as_str(),
        NotificationChange::Finish(f) => f.key.as_str(),
        NotificationChange::Remove(k) => k.as_str(),
    }
}

/// The name in a lake key (`core:lake:<what>:<name>`), for `what`.
fn named<'a>(running: &'a BTreeSet<String>, what: &str) -> Vec<&'a str> {
    let prefix = format!("{LAKE_KEY_PREFIX}{what}:");
    running
        .iter()
        .filter_map(|k| k.strip_prefix(prefix.as_str()))
        .collect()
}

fn running_key(running: &BTreeSet<String>, what: &str, name: Option<&str>) -> bool {
    let key = crate::notifications::lake_key(what, name);
    running.contains(key.as_str())
}

/// A copy's state from its node as kept (`now` judges its report's age).
fn copy_state(node: &auth_gateway::DrbdNode, now: std::time::SystemTime) -> CopyState {
    if node.state != DrbdNodeState::Active {
        return CopyState::Removed;
    }
    let Some(report) = node.fresh_report(now) else {
        return CopyState::Other;
    };
    let disk = reported_disk_state(report);
    match disk.as_deref() {
        Some("UpToDate") => CopyState::UpToDate,
        Some(d @ ("Failed" | "Diskless")) => CopyState::DiskLost(d.to_string()),
        _ => reported_sync_percent(report).map_or(CopyState::Other, CopyState::Syncing),
    }
}

/// What a rebalance moved, every pool together.
fn rebalance_facts(r: &Rebalance, stopped: bool) -> RebalanceFacts {
    RebalanceFacts {
        running: r.running,
        stopped,
        objects: r
            .pools
            .iter()
            .fold(0u64, |s, p| s.saturating_add(p.objects_moved)),
        bytes: r
            .pools
            .iter()
            .fold(0u64, |s, p| s.saturating_add(p.bytes_moved)),
    }
}

impl MachinesService {
    /// The lake's operations go to the bell through `store`.
    pub fn with_notifications(mut self, store: Arc<dyn NotificationStore>) -> Self {
        self.notifications = Some(store);
        self
    }

    /// Write `change` unless it is what was written last under its key.
    pub(super) async fn note(&self, change: Option<NotificationChange>) {
        let (Some(change), Some(store)) = (change, &self.notifications) else {
            return;
        };
        let key = key_of(&change).to_string();
        if self.lake_sent.0.lock().expect("sent").get(&key) == Some(&change) {
            return;
        }
        match store.apply(&change).await {
            Ok(_) => {
                self.lake_sent.0.lock().expect("sent").insert(key, change);
            }
            Err(e) => tracing::warn!(key, error = %e, "a lake notification not written"),
        }
    }

    /// One look at the lake's operations: each one's notification written
    /// when it changed.
    pub async fn lake_notices_round(&self) {
        let Some(store) = &self.notifications else {
            return;
        };
        let running: BTreeSet<String> = match store.running_keys(LAKE_KEY_PREFIX).await {
            Ok(keys) => keys.into_iter().collect(),
            Err(e) => {
                tracing::warn!(error = %e, "the lake's notifications not read");
                return;
            }
        };
        self.notice_layers(&running).await;
        self.notice_copies(&running).await;
        self.notice_move(&running).await;
        self.notice_pools(&running).await;
        self.notice_rebalance(&running).await;
    }

    /// Each layers bucket kept `running`: done once its table catalog
    /// holds tables, removed when unmarked meanwhile.
    async fn notice_layers(&self, running: &BTreeSet<String>) {
        let buckets = named(running, "layers");
        let Some(store) = &self.layers else {
            return;
        };
        if buckets.is_empty() {
            return;
        }
        let Ok(marked) = store.layers().await else {
            return;
        };
        let admin = self.data_adapter().await.ok();
        for bucket in buckets {
            let step = if !marked.iter().any(|m| m.bucket == bucket) {
                LayersStep::Unmarked
            } else {
                let Some(admin) = &admin else { continue };
                match admin.layers_namespaces(bucket).await {
                    Ok(ns) if !ns.is_empty() => LayersStep::Ready(ns),
                    _ => continue,
                }
            };
            self.note(layers_note(bucket, &step, true)).await;
        }
    }

    /// Each DRBD copy being written, and how the ones kept `running`
    /// ended.
    async fn notice_copies(&self, running: &BTreeSet<String>) {
        if self.lake_drbd.is_none() {
            return;
        }
        let (Ok(nodes), Ok(all)) = (self.lake_drbd_nodes().await, self.registry.list().await)
        else {
            return;
        };
        let now = self.clock.now();
        let mut seen = Vec::new();
        for node in &nodes {
            let Some(m) = all.iter().find(|m| m.id == node.machine_id) else {
                continue;
            };
            seen.push(m.name.clone());
            let state = copy_state(node, now);
            let kept = running_key(running, "drbd-sync", Some(&m.name));
            self.note(copy_note(&m.name, &state, kept)).await;
        }
        for machine in named(running, "drbd-sync") {
            if !seen.iter().any(|s| s == machine) {
                self.note(copy_note(machine, &CopyState::Removed, true))
                    .await;
            }
        }
    }

    /// The move into pools, the newest one.
    async fn notice_move(&self, running: &BTreeSet<String>) {
        let Ok(Some(m)) = self.lake_move().await else {
            return;
        };
        let facts = MoveFacts {
            id: m.id.clone(),
            pool: m.pool.clone(),
            state: m.state.as_str().to_string(),
            progress: m.progress.clone(),
            error: m.error.clone(),
        };
        let kept = running_key(running, "move", Some(&m.id));
        self.note(move_note(&facts, kept)).await;
    }

    /// Pools planned and forming, and pools taken out.
    async fn notice_pools(&self, running: &BTreeSet<String>) {
        if self.pool_plans.is_none() {
            return;
        }
        let (Ok(plans), Ok(stage), Ok(all)) = (
            self.pool_plans().await,
            self.lake_move_stage().await,
            self.registry.list().await,
        ) else {
            return;
        };
        let shape = layout(&stage, &plans, &all);
        let move_pool = match &stage {
            auth_gateway::MoveStage::Target(p) | auth_gateway::MoveStage::Moved(p) => {
                Some(p.clone())
            }
            auth_gateway::MoveStage::None => None,
        };
        let leaving = self.lake_pool_leaving().await.ok().flatten();
        let decommissioning = plans
            .iter()
            .any(|p| p.decommissioning.is_some() && p.removed.is_none());
        let live = if decommissioning {
            match self.main_adapter().await {
                Ok(Some(admin)) => admin.pools_state().await.ok().map(|s| s.pools),
                _ => None,
            }
        } else {
            None
        };
        for p in &plans {
            if Some(&p.name) == move_pool.as_ref() {
                continue;
            }
            // Adding it.
            if p.removed.is_none() {
                let waiting = shape
                    .waiting
                    .iter()
                    .find(|(n, _)| *n == p.name)
                    .map(|(_, w)| waiting_text(w));
                let kept = running_key(running, "pool-add", Some(&p.name));
                self.note(pool_add_note(
                    &p.name,
                    waiting.as_deref(),
                    p.formed.is_some(),
                    kept,
                ))
                .await;
            }
            // Taking it out.
            let kept = running_key(running, "pool-out", Some(&p.name));
            let step = match &leaving {
                Some(h) if h.pool == p.name && h.state == HandoverState::Settled => {
                    PoolOutStep::Left
                }
                Some(h) if h.pool == p.name => PoolOutStep::Leaving(h.error.clone()),
                _ if p.removed.is_some() => PoolOutStep::Left,
                _ if p.decommissioning.is_some() => {
                    match live.as_deref().and_then(|l| find_live(l, &p.nodes)) {
                        Some(pool) => match pool.decommission {
                            Decommission::Complete => PoolOutStep::Complete,
                            Decommission::Failed => PoolOutStep::Failed,
                            Decommission::Canceled => PoolOutStep::Canceled,
                            Decommission::Running | Decommission::None => {
                                let p = pool.progress.as_ref();
                                PoolOutStep::Moving {
                                    objects: p.map_or(0, |p| p.objects_moved),
                                    bytes: p.map_or(0, |p| p.bytes_moved),
                                    failed: p.map_or(0, |p| p.objects_failed),
                                }
                            }
                        },
                        None => PoolOutStep::Unknown,
                    }
                }
                _ if p.formed.is_some() => PoolOutStep::Canceled,
                _ => PoolOutStep::Unknown,
            };
            self.note(pool_out_note(&p.name, &step, kept)).await;
        }
    }

    /// A rebalance kept `running`: what moved, then its end.
    async fn notice_rebalance(&self, running: &BTreeSet<String>) {
        if !running_key(running, "rebalance", None) {
            return;
        }
        let Ok(Some(admin)) = self.main_adapter().await else {
            return;
        };
        let Ok(r) = admin.rebalance(None).await else {
            return;
        };
        self.note(rebalance_note(&rebalance_facts(&r, false), true))
            .await;
    }

    /// A person started (`start`) or stopped a rebalance: `r` is what the
    /// lake answered.
    pub(super) async fn notice_rebalance_set(&self, start: bool, r: &Rebalance) {
        let mut facts = rebalance_facts(r, !start);
        // Just started: RustFS may not say it runs yet.
        facts.running = start;
        self.note(rebalance_note(&facts, true)).await;
    }

    /// A bucket newly marked for layers: where its making stands.
    pub(super) async fn notice_layers_step(&self, bucket: &str, step: LayersStep) {
        self.note(layers_note(bucket, &step, true)).await;
    }
}
