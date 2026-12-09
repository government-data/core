//! A lake that grows by pools (finding 8 of the load test of 2026-12-09).

use std::collections::BTreeMap;

use auth_gateway::MachineRole::Lake;
use auth_gateway::{FormedPool, PoolPlan, PoolPlans};

use super::*;

#[derive(Default)]
struct Plans(Mutex<Vec<PoolPlan>>);

#[async_trait]
impl PoolPlans for Plans {
    async fn all(&self) -> Result<Vec<PoolPlan>, RepositoryError> {
        Ok(self.0.lock().unwrap().clone())
    }

    async fn define(
        &self,
        name: &str,
        nodes: &[String],
        _: &AdminId,
        _: SystemTime,
    ) -> Result<bool, RepositoryError> {
        let mut plans = self.0.lock().unwrap();
        if plans.iter().any(|p| p.name == name) {
            return Ok(false);
        }
        plans.push(PoolPlan {
            name: name.into(),
            nodes: nodes.to_vec(),
            formed: None,
            decommissioning: None,
            removed: None,
        });
        Ok(true)
    }

    async fn formed(&self, name: &str, drives: u16, at: SystemTime) -> Result<(), RepositoryError> {
        let mut plans = self.0.lock().unwrap();
        if let Some(p) = plans
            .iter_mut()
            .find(|p| p.name == name && p.formed.is_none())
        {
            p.formed = Some(FormedPool { at, drives });
        }
        Ok(())
    }

    async fn decommissioning(
        &self,
        name: &str,
        at: Option<SystemTime>,
    ) -> Result<bool, RepositoryError> {
        let mut plans = self.0.lock().unwrap();
        let found = plans.iter_mut().find(|p| p.name == name && p.in_lake());
        Ok(found.map(|p| p.decommissioning = at).is_some())
    }

    async fn removed(&self, name: &str, at: SystemTime) -> Result<bool, RepositoryError> {
        let mut plans = self.0.lock().unwrap();
        let found = plans.iter_mut().find(|p| p.name == name && p.in_lake());
        Ok(found.map(|p| p.removed = Some(at)).is_some())
    }
}

fn pooled() -> (World, Arc<Plans>) {
    let mut w = world();
    let plans = Arc::new(Plans::default());
    w.service = w.service.clone().with_pool_plans(plans.clone());
    (w, plans)
}

impl World {
    /// `name` joins with `token` saying `drives`, and is approved.
    async fn lake_joins(&self, token: &str, name: &str, drives: Option<u16>) -> Machine {
        let s = &self.service;
        let from = origin();
        let joined = s.join_with_drives(token, name, "csr", drives, &from);
        let m = joined.await.unwrap().machine;
        s.approve(&m.id, &admin(), &origin()).await.unwrap();
        m
    }

    async fn main_lake(&self, drives: Option<u16>) -> Machine {
        let (by, from) = (admin(), origin());
        let issued = self.service.issue_join_token(Lake, &by, &from);
        let token = issued.await.unwrap().token;
        self.lake_joins(&token, "lake-1", drives).await
    }

    async fn pool_token(
        &self,
        pool: &str,
        nodes: Option<&[&str]>,
        node: &str,
    ) -> Result<IssuedJoinToken, MachinesError> {
        let nodes: Option<Vec<String>> = nodes.map(|n| n.iter().map(|s| s.to_string()).collect());
        self.service
            .issue_lake_pool_token(pool, nodes.as_deref(), node, &admin(), &origin())
            .await
    }

    async fn values_of(&self, name: &str) -> BTreeMap<String, String> {
        let all = self.service.list().await.unwrap();
        let layout = self.service.lake_layout(&all).await.unwrap();
        let m = all.iter().find(|m| m.name == name).unwrap();
        MachinesService::lake_pool_values(m, &layout)
    }
}

fn pools(spec: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        (POOLS_VALUE.to_string(), spec.to_string()),
        (PEER_BIND_VALUE.to_string(), "0.0.0.0".to_string()),
    ])
}

fn waiting(pool: &str) -> BTreeMap<String, String> {
    BTreeMap::from([(WAITING_VALUE.to_string(), pool.to_string())])
}

#[tokio::test]
async fn a_machine_keeps_the_drives_it_joined_with() {
    let (w, _) = pooled();
    let m = w.main_lake(Some(4)).await;
    let all = w.service.list().await.unwrap();
    assert_eq!(all.iter().find(|x| x.id == m.id).unwrap().drives, Some(4));
    let issued = w
        .service
        .issue_join_token(Lake, &admin(), &origin())
        .await
        .unwrap();
    let refused = w
        .service
        .join_with_drives(&issued.token, "lake-9", "csr", Some(33), &origin())
        .await;
    assert_eq!(refused.unwrap_err(), JoinError::InvalidRequest);
}

#[tokio::test]
async fn a_pool_is_planned_with_its_first_token_and_formed_with_its_last_node() {
    let (w, plans) = pooled();
    w.main_lake(Some(4)).await;
    assert!(
        w.values_of("lake-1").await.is_empty(),
        "one pool: as it always ran"
    );

    let first = w
        .pool_token("more", Some(&["lake-2", "lake-3"]), "lake-2")
        .await
        .unwrap();
    assert_eq!(first.node.as_deref(), Some("lake-2"));
    let second = w.pool_token("more", None, "lake-3").await.unwrap();
    assert_eq!(plans.0.lock().unwrap().len(), 1);

    // Another name than the token's node is refused at the join.
    let from = origin();
    let wrong = w
        .service
        .join_with_drives(&second.token, "lake-4", "csr", Some(2), &from);
    assert_eq!(wrong.await.unwrap_err(), JoinError::NodeName);

    w.lake_joins(&first.token, "lake-2", Some(2)).await;
    assert_eq!(w.values_of("lake-2").await, waiting("more"));
    assert!(w.values_of("lake-1").await.is_empty());

    w.lake_joins(&second.token, "lake-3", Some(2)).await;
    let spec = "lake-1:4 lake-2,lake-3:2";
    for name in ["lake-1", "lake-2", "lake-3"] {
        assert_eq!(w.values_of(name).await, pools(spec), "{name}");
    }
    let formed = plans.0.lock().unwrap()[0].formed;
    assert_eq!(formed.map(|f| f.drives), Some(2));
}

#[tokio::test]
async fn a_pool_token_is_refused_when_the_lake_cannot_take_it() {
    let (w, _) = pooled();
    // No main lake machine yet, then one of one drive.
    let refused = w.pool_token("more", Some(&["lake-2"]), "lake-2").await;
    assert_eq!(refused.unwrap_err(), MachinesError::Invalid("main_pool"));
    w.main_lake(Some(1)).await;
    let refused = w.pool_token("more", Some(&["lake-2"]), "lake-2").await;
    assert_eq!(refused.unwrap_err(), MachinesError::Invalid("main_pool"));
}

#[tokio::test]
async fn a_pool_token_names_a_node_of_the_pool_and_its_own_nodes() {
    let (w, _) = pooled();
    w.main_lake(Some(4)).await;
    let refused = |r: Result<IssuedJoinToken, MachinesError>| r.unwrap_err();
    assert_eq!(
        refused(w.pool_token("main", Some(&["lake-2"]), "lake-2").await),
        MachinesError::Invalid("pool")
    );
    assert_eq!(
        refused(w.pool_token("more", None, "lake-2").await),
        MachinesError::Invalid("nodes")
    );
    assert_eq!(
        refused(
            w.pool_token("more", Some(&["lake-2", "lake-4"]), "lake-2")
                .await
        ),
        MachinesError::Invalid("nodes")
    );
    assert_eq!(
        refused(w.pool_token("more", Some(&["lake-1"]), "lake-1").await),
        MachinesError::Invalid("nodes")
    );
    assert_eq!(
        refused(w.pool_token("more", Some(&["lake-2"]), "lake-3").await),
        MachinesError::Invalid("node")
    );
    // Planned by its first token, a pool's nodes are its for good.
    assert!(w
        .pool_token("more", Some(&["lake-2"]), "lake-2")
        .await
        .is_ok());
    assert_eq!(
        refused(w.pool_token("more", Some(&["lake-5"]), "lake-5").await),
        MachinesError::Invalid("nodes")
    );
    assert_eq!(
        refused(w.pool_token("more", None, "lake-5").await),
        MachinesError::Invalid("node")
    );
    assert!(w.pool_token("more", None, "lake-2").await.is_ok());
}

#[test]
fn a_lake_machine_s_revision_covers_the_pools_it_is_given() {
    let role = "ab".repeat(32);
    assert_eq!(machine_revision(&role, &BTreeMap::new()), role);
    let two = machine_revision(&role, &pools("lake-1:4 lake-2:4"));
    let three = machine_revision(&role, &pools("lake-1:4 lake-2:4 lake-3:4"));
    let waits = machine_revision(&role, &waiting("more"));
    assert_eq!(two.len(), 64);
    assert!(two != role && two != three && waits != two && waits != role);
    assert_eq!(two, machine_revision(&role, &pools("lake-1:4 lake-2:4")));
}

#[path = "lake_pool_out.rs"]
mod lake_pool_out;
