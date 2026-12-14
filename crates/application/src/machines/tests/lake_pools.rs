//! A lake that grows by pools (finding 8 of the load test of 2026-12-09;
//! core decision 0110): its move into a first pool of four machines, then
//! pools of four after it.

use std::collections::BTreeMap;

use auth_gateway::MachineRole::Lake;
use auth_gateway::{
    FormedPool, HandoverState, LakeMove, LakeMoves, MoveState, PoolHandover, PoolPlan, PoolPlans,
};

use crate::machines::MoveError;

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

/// The lake's moves and the pools leaving it, in memory.
#[derive(Default)]
struct Moves(Mutex<Vec<LakeMove>>, Mutex<Vec<PoolHandover>>);

#[async_trait]
impl LakeMoves for Moves {
    async fn latest(&self) -> Result<Option<LakeMove>, RepositoryError> {
        let moves = self.0.lock().unwrap();
        Ok(moves
            .iter()
            .rev()
            .find(|m| m.state != MoveState::Aborted)
            .cloned())
    }

    async fn newest(&self) -> Result<Option<LakeMove>, RepositoryError> {
        Ok(self.0.lock().unwrap().last().cloned())
    }

    async fn start(
        &self,
        pool: &str,
        _: &AdminId,
        at: SystemTime,
    ) -> Result<Option<LakeMove>, RepositoryError> {
        let mut moves = self.0.lock().unwrap();
        if moves.iter().any(|m| m.state != MoveState::Aborted) {
            return Ok(None);
        }
        let m = LakeMove {
            id: format!("move-{}", moves.len()),
            pool: pool.into(),
            state: MoveState::Planned,
            started_at: at,
            updated_at: at,
            frozen_at: None,
            switched_at: None,
            error: None,
            progress: None,
        };
        moves.push(m.clone());
        Ok(Some(m))
    }

    async fn save(&self, m: &LakeMove, from: MoveState) -> Result<bool, RepositoryError> {
        let mut moves = self.0.lock().unwrap();
        let found = moves.iter_mut().find(|x| x.id == m.id && x.state == from);
        Ok(found.map(|x| *x = m.clone()).is_some())
    }

    async fn handover(&self) -> Result<Option<PoolHandover>, RepositoryError> {
        let all = self.1.lock().unwrap();
        Ok(all
            .iter()
            .find(|h| h.state != HandoverState::Settled)
            .cloned())
    }

    async fn start_handover(&self, pool: &str, at: SystemTime) -> Result<bool, RepositoryError> {
        let mut all = self.1.lock().unwrap();
        if all
            .iter()
            .any(|h| h.state != HandoverState::Settled || h.pool == pool)
        {
            return Ok(false);
        }
        all.push(PoolHandover {
            pool: pool.into(),
            state: HandoverState::Pausing,
            paused_at: at,
            updated_at: at,
            settle: None,
            error: None,
        });
        Ok(true)
    }

    async fn save_handover(
        &self,
        h: &PoolHandover,
        from: HandoverState,
    ) -> Result<bool, RepositoryError> {
        let mut all = self.1.lock().unwrap();
        let found = all.iter_mut().find(|x| x.pool == h.pool && x.state == from);
        Ok(found.map(|x| *x = h.clone()).is_some())
    }
}

impl Moves {
    /// The newest move put at `state` (a step the driver takes).
    fn put(&self, state: MoveState) {
        let mut moves = self.0.lock().unwrap();
        moves.last_mut().unwrap().state = state;
    }
}

fn pooled() -> (World, Arc<Plans>) {
    let (w, plans, _) = moving();
    (w, plans)
}

fn moving() -> (World, Arc<Plans>, Arc<Moves>) {
    let mut w = world();
    let plans = Arc::new(Plans::default());
    let moves = Arc::new(Moves::default());
    w.service = w
        .service
        .clone()
        .with_pool_plans(plans.clone())
        .with_lake_moves(moves.clone());
    (w, plans, moves)
}

fn four(prefix: &str) -> Vec<String> {
    (1..=4).map(|i| format!("{prefix}{i}")).collect()
}

fn spec4(prefix: &str) -> String {
    format!("{}:1", four(prefix).join(","))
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
        nodes: Option<&[String]>,
        node: &str,
    ) -> Result<IssuedJoinToken, MachinesError> {
        self.service
            .issue_lake_pool_token(pool, nodes, node, &admin(), &origin())
            .await
    }

    /// Every node of the planned `pool` joins with one drive.
    async fn pool_joins(&self, pool: &str, prefix: &str) {
        for node in four(prefix) {
            let token = self.pool_token(pool, None, &node).await.unwrap();
            self.lake_joins(&token.token, &node, Some(1)).await;
        }
    }

    /// The lake moved into `p1` (`lake-p1` … `lake-p4`).
    async fn moved(&self, moves: &Moves) {
        self.main_lake(Some(1)).await;
        let (by, from) = (admin(), origin());
        let nodes = four("lake-p");
        let started = self.service.start_lake_move("p1", &nodes, &by, &from);
        started.await.unwrap();
        self.pool_joins("p1", "lake-p").await;
        moves.put(MoveState::Switched);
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

/// `values` of a node of the move's pool, before the switch.
fn target(mut values: BTreeMap<String, String>) -> BTreeMap<String, String> {
    values.insert(MOVE_ROLE_VALUE.into(), "target".into());
    values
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
async fn the_moves_pool_forms_alone_beside_the_lake_with_its_fourth_node() {
    let (w, plans, moves) = moving();
    w.main_lake(Some(1)).await;
    let (by, from) = (admin(), origin());
    let nodes = four("lake-p");
    let m = w.service.start_lake_move("p1", &nodes, &by, &from);
    assert_eq!(m.await.unwrap().state, MoveState::Planned);
    assert_eq!(plans.0.lock().unwrap()[0].nodes, four("lake-p"));
    let nodes = four("lake-p");
    for node in &nodes[..3] {
        let token = w.pool_token("p1", None, node).await.unwrap();
        w.lake_joins(&token.token, node, Some(1)).await;
        assert_eq!(w.values_of(node).await, target(waiting("p1")));
    }
    let token = w.pool_token("p1", None, &nodes[3]).await.unwrap();
    // Another name than the token's node is refused at the join.
    let wrong = w
        .service
        .join_with_drives(&token.token, "lake-p9", "csr", Some(1), &from);
    assert_eq!(wrong.await.unwrap_err(), JoinError::NodeName);
    w.lake_joins(&token.token, &nodes[3], Some(1)).await;
    for node in &nodes {
        let want = target(pools(&spec4("lake-p")));
        assert_eq!(w.values_of(node).await, want, "{node}");
    }
    // The lake's own machine runs as it always did, its gate routing the
    // replication to the pool.
    let source = BTreeMap::from([
        (MOVE_ROLE_VALUE.to_string(), "source".to_string()),
        (MOVE_TARGETS_VALUE.to_string(), nodes.join(" ")),
    ]);
    assert_eq!(w.values_of("lake-1").await, source);
    assert_eq!(plans.0.lock().unwrap()[0].formed.map(|f| f.drives), Some(1));
    // Once moved, the pool is the lake's: the same values.
    moves.put(MoveState::Switched);
    assert_eq!(w.values_of("lake-p2").await, pools(&spec4("lake-p")));
}

#[tokio::test]
async fn a_move_is_asked_once_of_a_lake_with_its_first_machine() {
    let (w, _, moves) = moving();
    let (by, from) = (admin(), origin());
    let start = |pool: &'static str, nodes: Vec<String>| {
        let (s, by, from) = (w.service.clone(), by.clone(), from.clone());
        async move { s.start_lake_move(pool, &nodes, &by, &from).await }
    };
    let none = start("p1", four("lake-p")).await;
    assert_eq!(none.unwrap_err(), MoveError::NotAllowed("no_lake"));
    w.main_lake(Some(1)).await;
    let three = four("lake-p")[..3].to_vec();
    assert_eq!(
        start("p1", three).await.unwrap_err(),
        MoveError::Invalid("nodes")
    );
    let main = start("main", four("lake-p")).await;
    assert_eq!(main.unwrap_err(), MoveError::Invalid("pool"));
    let taken = start("p1", four("lake-")).await;
    assert_eq!(taken.unwrap_err(), MoveError::Invalid("nodes"));
    start("p1", four("lake-p")).await.unwrap();
    let again = start("p2", four("lake-q")).await;
    assert_eq!(again.unwrap_err(), MoveError::NotAllowed("moving"));
    // Given up before the switch, it may be asked again.
    let aborted = w.service.abort_lake_move(&by, &from).await.unwrap();
    assert_eq!(aborted.state, MoveState::Aborted);
    start("p1", four("lake-p")).await.unwrap();
    moves.put(MoveState::Switched);
    let abort = w.service.abort_lake_move(&by, &from).await;
    assert_eq!(abort.unwrap_err(), MoveError::NotAllowed("not_abortable"));
    let moved = start("p2", four("lake-q")).await;
    assert_eq!(moved.unwrap_err(), MoveError::NotAllowed("moved"));
    let actions: Vec<String> = w
        .audit
        .0
        .lock()
        .unwrap()
        .iter()
        .map(|e| e.action.clone())
        .collect();
    assert!(actions.contains(&"lake:move:started".to_string()));
    assert!(actions.contains(&"lake:move:aborted".to_string()));
}

#[tokio::test]
async fn the_lake_check_pauses_writes_at_the_source_then_fences_it() {
    let (w, _, moves) = moving();
    w.main_lake(Some(1)).await;
    let (by, from) = (admin(), origin());
    let s = &w.service;
    s.start_lake_move("p1", &four("lake-p"), &by, &from)
        .await
        .unwrap();
    assert_eq!(
        s.lake_move_refusal("lake-1", "qd-master", "PUT").await,
        None
    );
    moves.put(MoveState::Frozen);
    s.forget_move_gate();
    assert!(s.lake_frozen().await.unwrap());
    let refused = s.lake_move_refusal("lake-1", "qd-master", "PUT").await;
    assert_eq!(refused, Some("lake_moving"));
    assert_eq!(
        s.lake_move_refusal("lake-1", "qd-master", "GET").await,
        None
    );
    assert_eq!(s.lake_move_refusal("lake-1", "lake-p3", "PUT").await, None);
    moves.put(MoveState::Switched);
    s.forget_move_gate();
    let fenced = s.lake_move_refusal("lake-1", "qd-master", "GET").await;
    assert_eq!(fenced, Some("lake_moved"));
    // The source's machine may be retired now, its DRBD node or not.
    let all = s.list().await.unwrap();
    let lake_1 = all.iter().find(|m| m.name == "lake-1").unwrap();
    assert!(s.moved_away_from(lake_1).await.unwrap());
}

#[tokio::test]
async fn pools_after_the_move_are_four_machines_and_follow_it() {
    let (w, plans, moves) = moving();
    // Before the move no pool is planned but with it.
    w.main_lake(Some(1)).await;
    let early = w.pool_token("p2", Some(&four("lake-q")), "lake-q1").await;
    assert_eq!(early.unwrap_err(), MachinesError::Invalid("main_pool"));
    let (by, from) = (admin(), origin());
    w.service
        .start_lake_move("p1", &four("lake-p"), &by, &from)
        .await
        .unwrap();
    w.pool_joins("p1", "lake-p").await;
    moves.put(MoveState::Switched);
    let refused = |r: Result<IssuedJoinToken, MachinesError>| r.unwrap_err();
    assert_eq!(
        refused(w.pool_token("main", Some(&four("lake-q")), "lake-q1").await),
        MachinesError::Invalid("pool")
    );
    assert_eq!(
        refused(w.pool_token("p2", None, "lake-q1").await),
        MachinesError::Invalid("nodes")
    );
    let three = four("lake-q")[..3].to_vec();
    assert_eq!(
        refused(w.pool_token("p2", Some(&three), "lake-q1").await),
        MachinesError::Invalid("nodes")
    );
    assert_eq!(
        refused(w.pool_token("p2", Some(&four("lake-q")), "lake-r1").await),
        MachinesError::Invalid("node")
    );
    w.pool_token("p2", Some(&four("lake-q")), "lake-q1")
        .await
        .unwrap();
    assert_eq!(
        refused(w.pool_token("p2", None, "lake-r1").await),
        MachinesError::Invalid("node")
    );
    w.pool_joins("p2", "lake-q").await;
    let both = format!("{} {}", spec4("lake-p"), spec4("lake-q"));
    for node in ["lake-p1", "lake-q4"] {
        assert_eq!(w.values_of(node).await, pools(&both), "{node}");
    }
    assert_eq!(plans.0.lock().unwrap().len(), 2);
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
