//! The lake's one-time move into pools (core decision 0110), as a person
//! asks it in Settings → Lake: a pool of four machines of one disk each is
//! planned as the move's target, its nodes join, the core drives the move
//! ([`super::lake_move_drive`]) and the lake's check pauses writes at the
//! source for its last moment, then fences the source once `qd-lake` is the
//! pool's ([`MachinesService::lake_move_refusal`]). Before the switch it
//! may be aborted: the source serves as before. Audited as
//! `lake:move:<what>` on `lake/pool:<name>`.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use auth_gateway::{
    check_plan, LakeMove, LakeMoves, Machine, MachineRole, MachineState, MoveStage, MoveState,
    PlanRefusal,
};
use domain::{AdminId, AuditEventType, NewActionAudit, RepositoryError};

use crate::lake::LakeError;

use super::{main_lake_machine, MachinesService, Origin};

/// How long the lake check keeps what it read of the move.
const GATE_KEPT: Duration = Duration::from_secs(2);

/// Why a move could not be asked or given up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveError {
    /// Not now: `moving` (one under way), `moved` (the lake moved once),
    /// `no_lake` (no lake machine of no pool), `not_abortable`, `none`.
    NotAllowed(&'static str),
    /// `pool` or `nodes` out of form, or the nodes taken.
    Invalid(&'static str),
    /// The lake refused or did not answer.
    Lake(LakeError),
    /// No store of moves here.
    Unavailable,
    Backend(String),
}

impl From<RepositoryError> for MoveError {
    fn from(e: RepositoryError) -> Self {
        Self::Backend(e.to_string())
    }
}

/// What the lake check reads of the move, kept [`GATE_KEPT`].
#[derive(Debug, Clone, Default)]
pub(super) struct MoveGate {
    read: Option<(Instant, GateView)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct GateView {
    state: Option<MoveState>,
    /// The lake's machines of no pool: the move's source.
    sources: Vec<String>,
    /// The move's pool's nodes.
    targets: Vec<String>,
    /// A pool leaving the lake of pools: writes pause everywhere but
    /// between the lake's own machines.
    handover: bool,
    /// The machines of a pool (the lake's own, once moved).
    pooled: Vec<String>,
}

/// Whether the lake check refuses a request the gate of `asker` passes for
/// `named` with `method`, from where the move is.
fn refusal(view: &GateView, asker: &str, named: &str, method: &str) -> Option<&'static str> {
    let state = view.state?;
    let reads = method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD");
    let lake_own = named == asker || view.pooled.iter().any(|p| p == named);
    if view.handover && !reads && !lake_own {
        return Some("lake_paused");
    }
    if !view.sources.iter().any(|s| s == asker) {
        return None;
    }
    if state.switched() {
        // The source is out: Loki, Mimir and Trino try again and reach the
        // pool once their names follow `qd-lake`.
        return Some("lake_moved");
    }
    let own = named == asker || view.targets.iter().any(|t| t == named);
    (state == MoveState::Frozen && !reads && !own).then_some("lake_moving")
}

impl MachinesService {
    /// With the store of the lake's moves.
    pub fn with_lake_moves(mut self, moves: Arc<dyn LakeMoves>) -> Self {
        self.lake_moves = Some(moves);
        self
    }

    /// Where the lake stands with respect to the move; no store, none.
    pub async fn lake_move_stage(&self) -> Result<MoveStage, RepositoryError> {
        let Some(store) = &self.lake_moves else {
            return Ok(MoveStage::None);
        };
        Ok(MoveStage::of(store.latest().await?.as_ref()))
    }

    /// The newest move, aborted or not.
    pub async fn lake_move(&self) -> Result<Option<LakeMove>, MoveError> {
        let store = self.lake_moves.as_ref().ok_or(MoveError::Unavailable)?;
        Ok(store.newest().await?)
    }

    /// Whether the lake's writes are paused now (a move's last moment, or
    /// a pool leaving): the platform's lake jobs and the backups' copies
    /// wait.
    pub async fn lake_frozen(&self) -> Result<bool, RepositoryError> {
        let Some(store) = &self.lake_moves else {
            return Ok(false);
        };
        store.writes_paused().await
    }

    /// Asks the lake's move into the pool `pool` of `nodes` (four machines,
    /// one name with consecutive numbers), planned now if it is not.
    pub async fn start_lake_move(
        &self,
        pool: &str,
        nodes: &[String],
        by: &AdminId,
        origin: &Origin,
    ) -> Result<LakeMove, MoveError> {
        let store = self.lake_moves.as_ref().ok_or(MoveError::Unavailable)?;
        let plans_store = self.pool_plans.as_ref().ok_or(MoveError::Unavailable)?;
        if let Some(m) = store.latest().await? {
            let why = if m.state.switched() {
                "moved"
            } else {
                "moving"
            };
            return Err(MoveError::NotAllowed(why));
        }
        let all = self.registry.list().await?;
        if !main_lake_machine(&all).is_some_and(|m| m.pool.is_none()) {
            return Err(MoveError::NotAllowed("no_lake"));
        }
        let nodes = check_plan(pool, nodes).map_err(|r| match r {
            PlanRefusal::Name => MoveError::Invalid("pool"),
            _ => MoveError::Invalid("nodes"),
        })?;
        let plans = plans_store.all().await?;
        match plans.iter().find(|p| p.name == pool) {
            Some(plan) if plan.nodes != nodes || plan.removed.is_some() => {
                return Err(MoveError::Invalid("pool"));
            }
            Some(_) => {}
            None => {
                let taken = all
                    .iter()
                    .any(|m| nodes.contains(&m.name) && m.state != MachineState::Retired)
                    || plans
                        .iter()
                        .any(|p| p.nodes.iter().any(|n| nodes.contains(n)));
                if taken {
                    return Err(MoveError::Invalid("nodes"));
                }
                if !plans_store
                    .define(pool, &nodes, by, self.clock.now())
                    .await?
                {
                    return Err(MoveError::Invalid("pool"));
                }
            }
        }
        let started = store.start(pool, by, self.clock.now()).await?;
        let started = started.ok_or(MoveError::NotAllowed("moving"))?;
        self.audit_move(pool, "started", by, origin).await?;
        tracing::info!(pool, nodes = %nodes.join(","), "the lake's move into pools is asked");
        Ok(started)
    }

    /// Gives the move up before the switch: the replication is removed
    /// from the source, which serves as before.
    pub async fn abort_lake_move(
        &self,
        by: &AdminId,
        origin: &Origin,
    ) -> Result<LakeMove, MoveError> {
        let store = self.lake_moves.as_ref().ok_or(MoveError::Unavailable)?;
        let mut m = store.latest().await?.ok_or(MoveError::NotAllowed("none"))?;
        if !m.state.abortable() {
            return Err(MoveError::NotAllowed("not_abortable"));
        }
        let from = m.state;
        if from != MoveState::Planned {
            let source = self.move_source().await.map_err(MoveError::Lake)?;
            source
                .move_replication(false)
                .await
                .map_err(MoveError::Lake)?;
        }
        m.state = MoveState::Aborted;
        m.updated_at = self.clock.now();
        if !store.save(&m, from).await? {
            return Err(MoveError::NotAllowed("not_abortable"));
        }
        self.forget_move_gate();
        self.audit_move(&m.pool, "aborted", by, origin).await?;
        tracing::warn!(pool = %m.pool, from = from.as_str(), "the lake's move was given up: the lake stays where it was");
        Ok(m)
    }

    /// Whether the lake check refuses what the gate of `asker` passes for
    /// `named` with `method` (the original request's): while the move's
    /// writes pause, a write at the source's gates but the adapter's own
    /// and the move's; once switched, everything at the source's gates.
    /// `None` passes on to the machine's check.
    pub async fn lake_move_refusal(
        &self,
        asker: &str,
        named: &str,
        method: &str,
    ) -> Option<&'static str> {
        self.lake_moves.as_ref()?;
        let view = match self.move_gate_view().await {
            Ok(view) => view,
            Err(e) => {
                tracing::warn!(error = %e, "the lake check: the move not read, as if none");
                return None;
            }
        };
        refusal(&view, asker, named, method)
    }

    async fn move_gate_view(&self) -> Result<GateView, RepositoryError> {
        if let Some((at, view)) = &self.move_gate.lock().expect("move gate").read {
            if at.elapsed() < GATE_KEPT {
                return Ok(view.clone());
            }
        }
        let latest = match &self.lake_moves {
            Some(store) => store.latest().await?,
            None => None,
        };
        let view = match latest {
            None => GateView::default(),
            Some(m) => {
                let all = self.registry.list().await?;
                let plans = self.pool_plans().await.unwrap_or_default();
                let targets = plans
                    .iter()
                    .find(|p| p.name == m.pool)
                    .map(|p| p.nodes.clone())
                    .unwrap_or_default();
                let handover = match &self.lake_moves {
                    Some(store) => store.handover().await?.is_some(),
                    None => false,
                };
                GateView {
                    state: Some(m.state),
                    sources: move_sources(&all).map(|m| m.name.clone()).collect(),
                    targets,
                    handover,
                    pooled: all
                        .iter()
                        .filter(|m| m.pool.is_some())
                        .map(|m| m.name.clone())
                        .collect(),
                }
            }
        };
        self.move_gate.lock().expect("move gate").read = Some((Instant::now(), view.clone()));
        Ok(view)
    }

    /// Once the lake moved into pools: the addresses of its pools' serving
    /// nodes (approved, address known; a pool being taken out last), in
    /// the layout's order; none before (the lake is its first machine's).
    pub async fn lake_pool_addresses(
        &self,
        all: &[Machine],
    ) -> Result<Vec<String>, RepositoryError> {
        let stage = self.lake_move_stage().await?;
        if !stage.moved() {
            return Ok(Vec::new());
        }
        let plans = self.pool_plans().await.unwrap_or_default();
        let shape = auth_gateway::layout(&stage, &plans, all);
        let leaving = |pool: &str| {
            plans
                .iter()
                .any(|p| p.name == pool && p.decommissioning.is_some())
        };
        let mut pools: Vec<_> = shape.pools.iter().collect();
        pools.sort_by_key(|p| leaving(&p.name));
        let address = |node: &String| {
            all.iter()
                .find(|m| &m.name == node && m.state == MachineState::Approved)
                .and_then(|m| m.address.clone())
        };
        Ok(pools
            .iter()
            .flat_map(|p| p.nodes.iter().filter_map(address))
            .collect())
    }

    pub(super) fn forget_move_gate(&self) {
        self.move_gate.lock().expect("move gate").read = None;
    }

    /// Whether `machine` is one of the move's source machines and the lake
    /// moved: it may then be retired whatever its DRBD node says (the lake
    /// is no longer there).
    pub(super) async fn moved_away_from(&self, machine: &Machine) -> Result<bool, RepositoryError> {
        let is_source = machine.pool.is_none()
            && matches!(machine.role, MachineRole::Lake | MachineRole::LakeReplica);
        Ok(is_source && self.lake_move_stage().await?.moved())
    }

    pub(super) async fn audit_move(
        &self,
        pool: &str,
        what: &str,
        by: &AdminId,
        origin: &Origin,
    ) -> Result<(), RepositoryError> {
        let event = NewActionAudit {
            event_type: AuditEventType::ResourceChanged,
            admin_id: Some(by.clone()),
            service_account: None,
            job_id: None,
            action: format!("lake:move:{what}"),
            resource: format!("lake/pool:{pool}"),
            ip: origin.ip.clone(),
            user_agent: origin.user_agent.clone(),
            occurred_at: self.clock.now(),
        };
        self.record(event).await
    }
}

/// The lake's machines of no pool still there: the move's source.
pub(super) fn move_sources(all: &[Machine]) -> impl Iterator<Item = &Machine> {
    all.iter().filter(|m| {
        m.pool.is_none()
            && matches!(m.role, MachineRole::Lake | MachineRole::LakeReplica)
            && matches!(m.state, MachineState::Approved | MachineState::Draining)
    })
}

/// The move's gate view, shared by every clone of the service.
pub(super) type SharedMoveGate = Arc<Mutex<MoveGate>>;

#[cfg(test)]
mod tests {
    use super::*;

    fn view(state: MoveState) -> GateView {
        GateView {
            state: Some(state),
            sources: vec!["lake-1".into(), "lake-2".into()],
            targets: vec!["lake-p1".into(), "lake-p2".into()],
            ..GateView::default()
        }
    }

    #[test]
    fn writes_pause_everywhere_while_a_pool_leaves() {
        let v = GateView {
            state: Some(MoveState::Done),
            handover: true,
            pooled: vec!["lake-p1".into(), "lake-q1".into()],
            ..GateView::default()
        };
        assert_eq!(
            refusal(&v, "lake-p1", "qd-master", "PUT"),
            Some("lake_paused")
        );
        assert_eq!(
            refusal(&v, "lake-q1", "trino-worker", "DELETE"),
            Some("lake_paused")
        );
        assert_eq!(refusal(&v, "lake-p1", "qd-master", "GET"), None);
        // The lake's own machines between them pass.
        assert_eq!(refusal(&v, "lake-p1", "lake-q1", "PUT"), None);
        assert_eq!(refusal(&v, "lake-p1", "lake-p1", "PUT"), None);
        let calm = GateView {
            handover: false,
            ..v
        };
        assert_eq!(refusal(&calm, "lake-p1", "qd-master", "PUT"), None);
    }

    #[test]
    fn writes_pause_at_the_source_while_frozen() {
        let frozen = view(MoveState::Frozen);
        assert_eq!(
            refusal(&frozen, "lake-1", "qd-master", "PUT"),
            Some("lake_moving")
        );
        assert_eq!(
            refusal(&frozen, "lake-2", "trino-worker", "POST"),
            Some("lake_moving")
        );
        assert_eq!(refusal(&frozen, "lake-1", "qd-master", "GET"), None);
        assert_eq!(refusal(&frozen, "lake-1", "qd-master", "head"), None);
        // The adapter's own calls and the move's peers pass.
        assert_eq!(refusal(&frozen, "lake-1", "lake-1", "PUT"), None);
        assert_eq!(refusal(&frozen, "lake-1", "lake-p2", "DELETE"), None);
        // The target's gates are not the source's.
        assert_eq!(refusal(&frozen, "lake-p1", "qd-master", "PUT"), None);
    }

    #[test]
    fn the_source_is_fenced_once_switched_and_nothing_before_the_freeze() {
        for state in [MoveState::Switched, MoveState::Done] {
            let v = view(state);
            assert_eq!(
                refusal(&v, "lake-1", "qd-master", "GET"),
                Some("lake_moved")
            );
            assert_eq!(refusal(&v, "lake-1", "lake-1", "GET"), Some("lake_moved"));
            assert_eq!(refusal(&v, "lake-p3", "qd-master", "PUT"), None);
        }
        for state in [MoveState::Planned, MoveState::Replicating] {
            assert_eq!(refusal(&view(state), "lake-1", "qd-master", "PUT"), None);
        }
        assert_eq!(refusal(&GateView::default(), "lake-1", "x", "PUT"), None);
    }
}
