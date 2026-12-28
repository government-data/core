//! Taking a pool out of the lake (core decision 0108): its decommission
//! asked of the main lake's adapter, canceled, completed, the pool removed
//! from the layout, its nodes then retired.

use crate::lake::{
    Decommission, DecommissionProgress, LakeAdmin, LakeAdmins, LakeCredentialKind, LakeError,
    LakeGrant, LakeHealth, LakeKeys, ManagedPolicy, MoveInventory, MoveSettle, MoveSettled,
    PoolRef, PoolState, PoolsReload, PoolsReloaded, PoolsState, Rebalance, RebalancePool,
    ReloadState, ReplicaTarget, ReplicationState, ReplicationSync, RetentionRules, SessionPolicy,
    TableLocation, WarehouseMade,
};
use crate::machines::{LakePoolsView, PoolOutError, PoolPhase, REMOVED_VALUE};

use auth_gateway::Waiting;
use domain::AuditEventType;

use super::*;

/// A lake whose pools are `pools`, each changed as asked.
#[derive(Default)]
struct PoolLake {
    pools: Mutex<Vec<PoolState>>,
    asked: Mutex<Vec<String>>,
    down: Mutex<bool>,
    /// What each settle was asked.
    settled: Mutex<Vec<MoveSettle>>,
    /// The rebalance as the adapter says it (none started by default).
    rebalance: Mutex<Rebalance>,
}

impl PoolLake {
    fn with(nodes: &[&[&str]]) -> Arc<Self> {
        let lake = Self::default();
        *lake.pools.lock().unwrap() = nodes
            .iter()
            .enumerate()
            .map(|(i, n)| PoolState {
                index: i as u32,
                nodes: n.iter().map(|s| s.to_string()).collect(),
                drives: 4,
                total_bytes: 1000,
                free_bytes: 800,
                used_bytes: 200,
                decommission: Decommission::None,
                progress: None,
            })
            .collect();
        Arc::new(lake)
    }

    fn set(&self, nodes: &[String], to: Decommission) {
        let mut pools = self.pools.lock().unwrap();
        let pool = pools.iter_mut().find(|p| p.nodes == nodes).unwrap();
        pool.decommission = to;
    }

    fn with_pools(nodes: &[Vec<String>]) -> Arc<Self> {
        let refs: Vec<Vec<&str>> = nodes
            .iter()
            .map(|n| n.iter().map(String::as_str).collect())
            .collect();
        let refs: Vec<&[&str]> = refs.iter().map(Vec::as_slice).collect();
        Self::with(&refs)
    }
}

struct Lakes(Arc<PoolLake>);

impl LakeAdmins for Lakes {
    fn for_lake(&self, lake: &auth_gateway::Lake, node: &str) -> Arc<dyn LakeAdmin> {
        self.0
            .asked
            .lock()
            .unwrap()
            .push(format!("{} at {node}", lake.key()));
        Arc::new(OneLake(self.0.clone()))
    }
}

struct OneLake(Arc<PoolLake>);

fn not_here<T>() -> Result<T, LakeError> {
    Err(LakeError::Unknown("not asked in these tests".into()))
}

impl OneLake {
    fn change(&self, pool: &PoolRef, to: Decommission) -> Result<PoolState, LakeError> {
        let lake = &self.0;
        if *lake.down.lock().unwrap() {
            return Err(LakeError::Unavailable("no connection".into()));
        }
        let mut pools = lake.pools.lock().unwrap();
        let found = pools.iter_mut().find(|p| p.nodes == pool.nodes);
        let found = found.ok_or_else(|| LakeError::Unknown("no such pool".into()))?;
        if to == Decommission::Running && found.decommission == Decommission::Complete {
            return Err(LakeError::Conflict("already decommissioned".into()));
        }
        found.decommission = to;
        found.progress = (to == Decommission::Running).then_some(DecommissionProgress {
            started_at: None,
            objects_moved: 0,
            bytes_moved: 0,
            objects_failed: 0,
            bytes_failed: 0,
        });
        lake.asked
            .lock()
            .unwrap()
            .push(format!("{to:?} {}", pool.nodes.join(",")));
        Ok(found.clone())
    }
}

#[async_trait]
impl LakeAdmin for OneLake {
    async fn ensure_warehouse(
        &self,
        _: &str,
        _: &RetentionRules,
    ) -> Result<WarehouseMade, LakeError> {
        not_here()
    }
    async fn replicate(&self, _: &str, _: &ReplicaTarget) -> Result<ReplicationState, LakeError> {
        not_here()
    }
    async fn replication(&self, _: &str) -> Result<ReplicationSync, LakeError> {
        not_here()
    }
    async fn set_managed_policies(&self, _: &[ManagedPolicy]) -> Result<(), LakeError> {
        not_here()
    }
    async fn session_policy(&self, _: &LakeGrant) -> Result<SessionPolicy, LakeError> {
        not_here()
    }
    async fn ensure_credentials(
        &self,
        _: LakeCredentialKind,
        _: Option<&LakeKeys>,
    ) -> Result<LakeKeys, LakeError> {
        not_here()
    }
    async fn health(&self) -> Result<LakeHealth, LakeError> {
        not_here()
    }
    async fn pools_state(&self) -> Result<PoolsState, LakeError> {
        if *self.0.down.lock().unwrap() {
            return Err(LakeError::Unavailable(
                "GET pools/state: no connection".into(),
            ));
        }
        Ok(PoolsState {
            pools: self.0.pools.lock().unwrap().clone(),
        })
    }
    async fn decommission_pool(&self, pool: &PoolRef) -> Result<PoolState, LakeError> {
        self.change(pool, Decommission::Running)
    }
    async fn reload_pools(&self, pools: &PoolsReload) -> Result<PoolsReloaded, LakeError> {
        let spec: Vec<String> = pools.pools.iter().map(|p| p.nodes.join(",")).collect();
        self.0
            .asked
            .lock()
            .unwrap()
            .push(format!("reload {}", spec.join(" ")));
        Ok(PoolsReloaded {
            state: ReloadState::Reloaded,
            detail: None,
        })
    }
    async fn cancel_pool_decommission(&self, pool: &PoolRef) -> Result<PoolState, LakeError> {
        self.change(pool, Decommission::None)
    }
    async fn move_inventory(&self) -> Result<MoveInventory, LakeError> {
        self.0.asked.lock().unwrap().push("inventory".into());
        Ok(MoveInventory {
            tables: vec![TableLocation {
                warehouse: "qd-lake".into(),
                namespace: "bronze".into(),
                name: "t0".into(),
                location: "s3://qd-lake/bronze/t0/metadata/00003.metadata.json".into(),
            }],
            ..MoveInventory::default()
        })
    }
    async fn rebalance(&self, start: Option<bool>) -> Result<Rebalance, LakeError> {
        let mut r = self.0.rebalance.lock().unwrap();
        match start {
            Some(true) => {
                let pools = self.0.pools.lock().unwrap();
                *r = Rebalance {
                    started: true,
                    running: true,
                    pools: pools
                        .iter()
                        .map(|p| RebalancePool {
                            index: p.index,
                            status: "Started".into(),
                            used: p.used_bytes as f64 / p.total_bytes as f64,
                            objects_moved: 7,
                            bytes_moved: 2048,
                        })
                        .collect(),
                };
            }
            Some(false) => r.running = false,
            None => {}
        }
        Ok(r.clone())
    }
    async fn move_settle(&self, settle: &MoveSettle) -> Result<MoveSettled, LakeError> {
        self.0.settled.lock().unwrap().push(settle.clone());
        Ok(MoveSettled {
            registered: settle.tables.len() as u64,
            ..MoveSettled::default()
        })
    }
}

/// A lake moved into `p1` (`lake-p*`), then grown by `p2` (`lake-q*`).
async fn two_pools() -> (World, Arc<Plans>, Arc<PoolLake>) {
    let (mut w, plans, moves) = moving();
    let lake = PoolLake::with_pools(&[four("lake-p"), four("lake-q")]);
    w.service = w
        .service
        .clone()
        .with_lake_admin(Arc::new(Lakes(lake.clone())));
    w.moved(&moves).await;
    w.pool_token("p2", Some(&four("lake-q")), "lake-q1")
        .await
        .unwrap();
    w.pool_joins("p2", "lake-q").await;
    let both = format!("{} {}", spec4("lake-p"), spec4("lake-q"));
    assert_eq!(w.values_of("lake-p1").await, pools(&both));
    (w, plans, lake)
}

fn phases(view: &LakePoolsView) -> Vec<(String, PoolPhase)> {
    view.pools
        .iter()
        .map(|p| (p.name.clone(), p.phase.clone()))
        .collect()
}

#[tokio::test]
async fn the_pools_are_listed_with_what_the_lake_says() {
    let (w, _, lake) = two_pools().await;
    let view = w.service.lake_pools().await.unwrap();
    assert_eq!(view.lake_error, None);
    let want = vec![
        ("p1".to_string(), PoolPhase::Formed),
        ("p2".to_string(), PoolPhase::Formed),
    ];
    assert_eq!(phases(&view), want);
    assert_eq!(view.pools[0].nodes, four("lake-p"));
    assert_eq!(view.pools[1].live.as_ref().map(|p| p.used_bytes), Some(200));
    assert_eq!(view.pools[1].drives, Some(1));
    // Asked of the lake by its stable name.
    assert!(lake
        .asked
        .lock()
        .unwrap()
        .iter()
        .any(|a| a.ends_with("at https://qd-lake")));

    // A plan not formed is listed waiting, with why; the lake down is said.
    w.pool_token("p3", Some(&four("lake-r")), "lake-r1")
        .await
        .unwrap();
    *lake.down.lock().unwrap() = true;
    let view = w.service.lake_pools().await.unwrap();
    let why = Waiting::Nodes(four("lake-r"));
    assert_eq!(view.pools[2].phase, PoolPhase::Waiting(why));
    assert!(view.lake_error.unwrap().contains("no connection"));
    assert!(view.pools.iter().all(|p| p.live.is_none()));
}

#[tokio::test]
async fn a_pool_is_decommissioned_canceled_and_audited() {
    let (w, plans, lake) = two_pools().await;
    let (by, from) = (admin(), origin());
    let started = w
        .service
        .decommission_lake_pool("p2", &by, &from)
        .await
        .unwrap();
    assert_eq!(started.decommission, Decommission::Running);
    assert!(plans.0.lock().unwrap()[1].decommissioning.is_some());
    let view = w.service.lake_pools().await.unwrap();
    assert_eq!(view.pools[1].phase, PoolPhase::Decommissioning);
    // Still in the lake: every node keeps both pools.
    let both = format!("{} {}", spec4("lake-p"), spec4("lake-q"));
    assert_eq!(w.values_of("lake-q2").await, pools(&both));

    let canceled = w
        .service
        .cancel_lake_pool_decommission("p2", &by, &from)
        .await;
    assert_eq!(canceled.unwrap().decommission, Decommission::None);
    assert!(plans.0.lock().unwrap()[1].decommissioning.is_none());
    let asked = lake.asked.lock().unwrap().clone();
    let q = four("lake-q").join(",");
    assert!(asked.contains(&format!("Running {q}")) && asked.contains(&format!("None {q}")));

    let events = w.audit.0.lock().unwrap().clone();
    let pool_events: Vec<_> = events
        .iter()
        .filter(|e| e.resource == "lake/pool:p2")
        .map(|e| (e.event_type, e.action.clone()))
        .collect();
    assert_eq!(
        pool_events,
        [
            (
                AuditEventType::ResourceChanged,
                "lake:pool:decommission".to_string()
            ),
            (
                AuditEventType::ResourceChanged,
                "lake:pool:decommission-canceled".to_string()
            ),
        ]
    );
}

#[tokio::test]
async fn a_pool_leaves_the_lake_only_once_its_decommission_is_complete() {
    let (w, plans, lake) = two_pools().await;
    let (by, from) = (admin(), origin());
    let q1 = w
        .service
        .list()
        .await
        .unwrap()
        .into_iter()
        .find(|m| m.name == "lake-q1")
        .unwrap();
    // Its node holds the lake's data: not retired.
    let refused = w.service.retire(&q1.id, &by, &from).await;
    assert_eq!(refused.unwrap_err(), MachinesError::InLakePool);

    w.service
        .decommission_lake_pool("p2", &by, &from)
        .await
        .unwrap();
    let early = w.service.remove_lake_pool("p2", &by, &from).await;
    assert_eq!(early.unwrap_err(), PoolOutError::NotAllowed("not_complete"));

    lake.set(&four("lake-q"), Decommission::Complete);
    w.service.remove_lake_pool("p2", &by, &from).await.unwrap();
    // It leaves with writes paused, its catalog kept first (RustFS keeps a
    // table bucket's catalog where a decommission does not move it).
    assert!(w.service.lake_frozen().await.unwrap());
    let twice = w.service.remove_lake_pool("p2", &by, &from).await;
    assert_eq!(twice.unwrap_err(), PoolOutError::NotAllowed("leaving"));
    w.service.drive_lake_move().await.unwrap();
    assert!(
        plans.0.lock().unwrap()[1].removed.is_none(),
        "writes under way end first"
    );
    w.advance(crate::machines::FREEZE_GRACE + Duration::from_secs(1));
    w.service.drive_lake_move().await.unwrap();
    assert!(plans.0.lock().unwrap()[1].removed.is_some());
    // RustFS took the pools without it live before it left the layout.
    let p = four("lake-p").join(",");
    assert!(lake.asked.lock().unwrap().contains(&format!("reload {p}")));
    assert!(lake
        .asked
        .lock()
        .unwrap()
        .contains(&"inventory".to_string()));
    // Until the lake serves without it, nothing is settled; then the
    // catalog is made again and writes go on.
    w.service.drive_lake_move().await.unwrap();
    assert!(lake.settled.lock().unwrap().is_empty());
    assert!(w.service.lake_frozen().await.unwrap());
    lake.pools
        .lock()
        .unwrap()
        .retain(|p| p.nodes != four("lake-q"));
    w.service.drive_lake_move().await.unwrap();
    let settled = lake.settled.lock().unwrap().clone();
    assert_eq!(settled.len(), 1);
    assert_eq!(settled[0].tables[0].name, "t0");
    assert!(!w.service.lake_frozen().await.unwrap());
    // The lake is of one pool again; the removed pool's nodes stop RustFS.
    assert_eq!(w.values_of("lake-p1").await, pools(&spec4("lake-p")));
    let removed = BTreeMap::from([(REMOVED_VALUE.to_string(), "p2".to_string())]);
    assert_eq!(w.values_of("lake-q3").await, removed);
    let view = w.service.lake_pools().await.unwrap();
    assert_eq!(view.pools[1].phase, PoolPhase::Removed);
    assert_eq!(view.pools[1].live, None);

    // Once, and nothing more is done to it; its node is retired now.
    let again = w.service.remove_lake_pool("p2", &by, &from).await;
    assert_eq!(again.unwrap_err(), PoolOutError::NotAllowed("removed"));
    let again = w.service.decommission_lake_pool("p2", &by, &from).await;
    assert_eq!(again.unwrap_err(), PoolOutError::NotAllowed("removed"));
    w.service.retire(&q1.id, &by, &from).await.unwrap();
}

#[tokio::test]
async fn a_pool_is_not_taken_out_without_room_nor_the_last_one() {
    let (w, _, lake) = two_pools().await;
    let (by, from) = (admin(), origin());
    {
        let mut pools = lake.pools.lock().unwrap();
        pools[1].used_bytes = 450;
        pools[0].free_bytes = 800;
    }
    let tight = w.service.decommission_lake_pool("p2", &by, &from).await;
    assert_eq!(tight.unwrap_err(), PoolOutError::NotAllowed("no_room"));
    lake.pools.lock().unwrap().truncate(1);
    let last = w.service.decommission_lake_pool("p1", &by, &from).await;
    assert_eq!(last.unwrap_err(), PoolOutError::NotAllowed("last"));
}

#[tokio::test]
async fn the_main_pool_and_a_pool_not_formed_are_not_taken_out() {
    let (w, _, lake) = two_pools().await;
    let (by, from) = (admin(), origin());
    let main = w.service.decommission_lake_pool("main", &by, &from).await;
    assert_eq!(main.unwrap_err(), PoolOutError::NotAllowed("main"));
    let unknown = w.service.decommission_lake_pool("nope", &by, &from).await;
    assert_eq!(unknown.unwrap_err(), PoolOutError::NotFound);
    w.pool_token("p3", Some(&four("lake-r")), "lake-r1")
        .await
        .unwrap();
    let waiting = w.service.decommission_lake_pool("p3", &by, &from).await;
    assert_eq!(waiting.unwrap_err(), PoolOutError::NotAllowed("not_formed"));
    // A refusal of the lake is the lake's, and nothing is kept.
    *lake.down.lock().unwrap() = true;
    let down = w.service.decommission_lake_pool("p2", &by, &from).await;
    assert!(matches!(
        down.unwrap_err(),
        PoolOutError::Lake(LakeError::Unavailable(_))
    ));
    let view_plans = w.service.pool_plans().await.unwrap();
    assert!(view_plans[1].decommissioning.is_none());
}

#[tokio::test]
async fn before_the_move_no_pool_is_taken_out() {
    let (w, _, _) = moving();
    w.main_lake(Some(1)).await;
    let (by, from) = (admin(), origin());
    w.service
        .start_lake_move("p1", &four("lake-p"), &by, &from)
        .await
        .unwrap();
    w.pool_joins("p1", "lake-p").await;
    let early = w.service.decommission_lake_pool("p1", &by, &from).await;
    assert_eq!(early.unwrap_err(), PoolOutError::NotAllowed("not_moved"));
    let view = w.service.lake_pools().await.unwrap();
    assert_eq!(view.pools[0].phase, PoolPhase::Formed);
    assert!(view.pools[0].live.is_none());
}

#[tokio::test]
async fn one_pool_is_listed_with_its_machines_though_nothing_rebalances() {
    let (w, _, lake) = two_pools().await;
    lake.pools.lock().unwrap().truncate(1);
    let view = w.service.lake_rebalance().await.unwrap();
    assert_eq!(view.refusal, Some("one_pool"));
    assert!(!view.started && !view.running);
    assert_eq!(view.pools.len(), 1);
    let p = &view.pools[0];
    assert_eq!(p.name.as_deref(), Some("p1"));
    assert_eq!(p.nodes, four("lake-p"));
    assert_eq!((p.total_bytes, p.used_bytes), (1000, 200));
    assert!((p.used - 0.2).abs() < 1e-9);
    assert_eq!(p.rebalance, None);
}

#[tokio::test]
async fn two_pools_are_listed_before_any_rebalance_then_with_what_it_moves() {
    let (w, _, lake) = two_pools().await;
    lake.pools.lock().unwrap()[0].used_bytes = 700;
    let view = w.service.lake_rebalance().await.unwrap();
    assert_eq!(view.refusal, None);
    assert!(!view.started);
    let named: Vec<_> = view.pools.iter().map(|p| p.name.clone()).collect();
    assert_eq!(named, [Some("p1".to_string()), Some("p2".to_string())]);
    assert_eq!(view.pools[1].nodes, four("lake-q"));
    assert!(view.pools.iter().all(|p| p.rebalance.is_none()));
    assert!((view.spread - 0.5).abs() < 1e-9);

    let (by, from) = (admin(), origin());
    let started = w.service.set_lake_rebalance(true, &by, &from).await;
    let started = started.unwrap();
    assert!(started.running);
    assert_eq!(started.refusal, Some("running"));
    assert_eq!(started.pools.len(), 2);
    let view = w.service.lake_rebalance().await.unwrap();
    assert_eq!(view.pools[0].nodes, four("lake-p"));
    let said = view.pools[1].rebalance.as_ref().unwrap();
    assert_eq!((said.status.as_str(), said.objects_moved), ("Started", 7));
    let stopped = w.service.set_lake_rebalance(false, &by, &from).await;
    assert!(!stopped.unwrap().running);
}

#[tokio::test]
async fn a_pool_formed_reaches_the_running_lake_through_rustfs_reload() {
    let (w, _, lake) = two_pools().await;
    // The second pool formed; the lake still runs the first alone.
    lake.pools.lock().unwrap().truncate(1);
    w.service.drive_lake_move().await.unwrap();
    let both = format!(
        "reload {} {}",
        four("lake-p").join(","),
        four("lake-q").join(",")
    );
    let reloads = |lake: &PoolLake| {
        lake.asked
            .lock()
            .unwrap()
            .iter()
            .filter(|a| a.starts_with("reload"))
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(reloads(&lake), std::slice::from_ref(&both));
    // Once RustFS runs both, nothing more is asked.
    *lake.pools.lock().unwrap() = PoolLake::with_pools(&[four("lake-p"), four("lake-q")])
        .pools
        .lock()
        .unwrap()
        .clone();
    w.service.drive_lake_move().await.unwrap();
    assert_eq!(reloads(&lake), [both]);
}
