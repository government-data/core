//! Taking a pool out of the lake (core decision 0108): its decommission
//! asked of the main lake's adapter, canceled, completed, the pool removed
//! from the layout, its nodes then retired.

use crate::lake::{
    Decommission, DecommissionProgress, LakeAdmin, LakeAdmins, LakeCredentialKind, LakeError,
    LakeGrant, LakeHealth, LakeKeys, ManagedPolicy, PoolRef, PoolState, PoolsState, ReplicaTarget,
    ReplicationState, ReplicationSync, RetentionRules, SessionPolicy, WarehouseMade,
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
                free_bytes: 600,
                used_bytes: 400,
                decommission: Decommission::None,
                progress: None,
            })
            .collect();
        Arc::new(lake)
    }

    fn set(&self, nodes: &[&str], to: Decommission) {
        let mut pools = self.pools.lock().unwrap();
        let pool = pools.iter_mut().find(|p| p.nodes == nodes).unwrap();
        pool.decommission = to;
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
    async fn cancel_pool_decommission(&self, pool: &PoolRef) -> Result<PoolState, LakeError> {
        self.change(pool, Decommission::None)
    }
}

/// A lake of two pools, `main` on lake-1 and `more` on lake-2, formed.
async fn two_pools() -> (World, Arc<Plans>, Arc<PoolLake>) {
    let (mut w, plans) = pooled();
    let lake = PoolLake::with(&[&["lake-1"], &["lake-2"]]);
    w.service = w
        .service
        .clone()
        .with_lake_admin(Arc::new(Lakes(lake.clone())));
    w.main_lake(Some(4)).await;
    let token = w
        .pool_token("more", Some(&["lake-2"]), "lake-2")
        .await
        .unwrap();
    w.lake_joins(&token.token, "lake-2", Some(4)).await;
    assert_eq!(w.values_of("lake-1").await, pools("lake-1:4 lake-2:4"));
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
        ("main".to_string(), PoolPhase::Main),
        ("more".to_string(), PoolPhase::Formed),
    ];
    assert_eq!(phases(&view), want);
    assert_eq!(view.pools[0].nodes, ["lake-1"]);
    assert_eq!(view.pools[1].live.as_ref().map(|p| p.used_bytes), Some(400));
    assert_eq!(view.pools[1].drives, Some(4));
    // Asked of the main lake, at its machine's gate.
    assert!(lake
        .asked
        .lock()
        .unwrap()
        .iter()
        .any(|a| a.ends_with("at https://lake-1")));

    // A plan not formed is listed waiting, with why; the lake down is said.
    w.pool_token("third", Some(&["lake-3"]), "lake-3")
        .await
        .unwrap();
    *lake.down.lock().unwrap() = true;
    let view = w.service.lake_pools().await.unwrap();
    let why = Waiting::Nodes(vec!["lake-3".into()]);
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
        .decommission_lake_pool("more", &by, &from)
        .await
        .unwrap();
    assert_eq!(started.decommission, Decommission::Running);
    assert!(plans.0.lock().unwrap()[0].decommissioning.is_some());
    let view = w.service.lake_pools().await.unwrap();
    assert_eq!(view.pools[1].phase, PoolPhase::Decommissioning);
    // Still in the lake: every node keeps both pools.
    assert_eq!(w.values_of("lake-2").await, pools("lake-1:4 lake-2:4"));

    let canceled = w
        .service
        .cancel_lake_pool_decommission("more", &by, &from)
        .await;
    assert_eq!(canceled.unwrap().decommission, Decommission::None);
    assert!(plans.0.lock().unwrap()[0].decommissioning.is_none());
    let asked = lake.asked.lock().unwrap().clone();
    assert!(
        asked.contains(&"Running lake-2".to_string()) && asked.contains(&"None lake-2".to_string())
    );

    let events = w.audit.0.lock().unwrap().clone();
    let pool_events: Vec<_> = events
        .iter()
        .filter(|e| e.resource == "lake/pool:more")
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
    let lake_2 = w
        .service
        .list()
        .await
        .unwrap()
        .into_iter()
        .find(|m| m.name == "lake-2")
        .unwrap();
    // Its node holds the lake's data: not retired.
    let refused = w.service.retire(&lake_2.id, &by, &from).await;
    assert_eq!(refused.unwrap_err(), MachinesError::InLakePool);

    w.service
        .decommission_lake_pool("more", &by, &from)
        .await
        .unwrap();
    let early = w.service.remove_lake_pool("more", &by, &from).await;
    assert_eq!(early.unwrap_err(), PoolOutError::NotAllowed("not_complete"));

    lake.set(&["lake-2"], Decommission::Complete);
    w.service
        .remove_lake_pool("more", &by, &from)
        .await
        .unwrap();
    assert!(plans.0.lock().unwrap()[0].removed.is_some());
    // The lake is of one pool again; the removed pool's node stops RustFS.
    assert!(w.values_of("lake-1").await.is_empty());
    let removed = BTreeMap::from([(REMOVED_VALUE.to_string(), "more".to_string())]);
    assert_eq!(w.values_of("lake-2").await, removed);
    let view = w.service.lake_pools().await.unwrap();
    assert_eq!(view.pools[1].phase, PoolPhase::Removed);
    assert_eq!(view.pools[1].live, None);

    // Once, and nothing more is done to it; its node is retired now.
    let again = w.service.remove_lake_pool("more", &by, &from).await;
    assert_eq!(again.unwrap_err(), PoolOutError::NotAllowed("removed"));
    let again = w.service.decommission_lake_pool("more", &by, &from).await;
    assert_eq!(again.unwrap_err(), PoolOutError::NotAllowed("removed"));
    w.service.retire(&lake_2.id, &by, &from).await.unwrap();
}

#[tokio::test]
async fn the_main_pool_and_a_pool_not_formed_are_not_taken_out() {
    let (w, _, lake) = two_pools().await;
    let (by, from) = (admin(), origin());
    let main = w.service.decommission_lake_pool("main", &by, &from).await;
    assert_eq!(main.unwrap_err(), PoolOutError::NotAllowed("main"));
    let unknown = w.service.decommission_lake_pool("nope", &by, &from).await;
    assert_eq!(unknown.unwrap_err(), PoolOutError::NotFound);
    w.pool_token("third", Some(&["lake-3"]), "lake-3")
        .await
        .unwrap();
    let waiting = w.service.decommission_lake_pool("third", &by, &from).await;
    assert_eq!(waiting.unwrap_err(), PoolOutError::NotAllowed("not_formed"));
    // A refusal of the lake is the lake's, and nothing is kept.
    *lake.down.lock().unwrap() = true;
    let down = w.service.decommission_lake_pool("more", &by, &from).await;
    assert!(matches!(
        down.unwrap_err(),
        PoolOutError::Lake(LakeError::Unavailable(_))
    ));
    let view_plans = w.service.pool_plans().await.unwrap();
    assert!(view_plans[0].decommissioning.is_none());
}
