//! The lake's one-time move into pools (core decision 0110). A lake starts
//! on one machine with one disk (and an optional DRBD copy of it) and grows
//! that disk; near its size limit a person moves it, once, into a pool of
//! four machines of one disk each (erasure coded, two parity): the pool
//! joins as the move's target, a RustFS deployment of its own; RustFS's
//! site replication copies every bucket, version, lock and user onto it;
//! once both sides hold the same, writes pause for a moment (the lake
//! check refuses writes at the source's gates, the platform's lake jobs
//! wait), every table's current metadata is checked on the target, the
//! replication is removed, the target registers the source's tables at the
//! same metadata and takes the buckets' rules again, and `qd-lake` is
//! pointed at the pool. The source's machines are then fenced (the check
//! refuses them) and wait to be retired. Before the switch a move can be
//! aborted: the source was never changed.
//!
//! From the switch the lake is a lake of pools: the move's pool first,
//! then every pool added after it, each of four machines of one disk.

use std::time::SystemTime;

use crate::domain::RepositoryError;

/// The machines a pool has, each with one disk (EC:2 over four drives).
pub const POOL_NODES: usize = 4;

/// Where a move is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveState {
    /// Asked: waits for the target pool to form.
    Planned,
    /// The site replication runs; the buckets are compared.
    Replicating,
    /// Writes paused at the source: the last objects, the tables' metadata,
    /// the replication removed, the target settled.
    Frozen,
    /// `qd-lake` is the pool's; the source's machines are fenced.
    Switched,
    /// The source's machines are retired.
    Done,
    /// Given up before the switch: the source serves as before.
    Aborted,
}

impl MoveState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::Replicating => "replicating",
            Self::Frozen => "frozen",
            Self::Switched => "switched",
            Self::Done => "done",
            Self::Aborted => "aborted",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "planned" => Self::Planned,
            "replicating" => Self::Replicating,
            "frozen" => Self::Frozen,
            "switched" => Self::Switched,
            "done" => Self::Done,
            "aborted" => Self::Aborted,
            _ => return None,
        })
    }

    /// Whether the move is still to finish (not done, not aborted).
    pub fn open(self) -> bool {
        !matches!(self, Self::Done | Self::Aborted)
    }

    /// Whether `qd-lake` is the pool's.
    pub fn switched(self) -> bool {
        matches!(self, Self::Switched | Self::Done)
    }

    /// Whether a person may still give it up.
    pub fn abortable(self) -> bool {
        matches!(self, Self::Planned | Self::Replicating | Self::Frozen)
    }
}

/// A move, as kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LakeMove {
    pub id: String,
    /// The target pool's plan.
    pub pool: String,
    pub state: MoveState,
    pub started_at: SystemTime,
    pub updated_at: SystemTime,
    /// When writes were paused, while frozen and after.
    pub frozen_at: Option<SystemTime>,
    /// When `qd-lake` became the pool's.
    pub switched_at: Option<SystemTime>,
    /// The last step's error, kept until a step passes.
    pub error: Option<String>,
    /// What the last comparison found (a short text for the page).
    pub progress: Option<String>,
}

/// Where the lake stands with respect to a move, for its layout and its
/// name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum MoveStage {
    /// No move: the lake is its first machine's (and its copies').
    #[default]
    None,
    /// A move under way into the pool `0`: that pool forms as a lake of
    /// its own, the source still serves.
    Target(String),
    /// Moved into the pool `0`: the lake is its pools'.
    Moved(String),
}

impl MoveStage {
    /// From the newest move that was not aborted.
    pub fn of(latest: Option<&LakeMove>) -> Self {
        match latest {
            Some(m) if m.state.switched() => Self::Moved(m.pool.clone()),
            Some(m) if m.state.open() => Self::Target(m.pool.clone()),
            _ => Self::None,
        }
    }

    pub fn moved(&self) -> bool {
        matches!(self, Self::Moved(_))
    }
}

/// Where a pool's leaving stands with respect to the lake's table catalog.
/// RustFS keeps a table bucket's catalog in a hidden prefix that a
/// decommission does not move: once the pool leaves, every object of the
/// bucket is refused until the catalog is made again on the pools left.
/// So a pool leaves with writes paused: the tables' current metadata and
/// the buckets' rules are read while the pool is still in the lake, the
/// pool then leaves, and once the lake serves without it the table bucket
/// is enabled again and every table registered at its kept metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoverState {
    /// Writes paused; the catalog is read once those under way ended.
    Pausing,
    /// The catalog kept; the pool left; waiting for the lake without it.
    Kept,
    /// The catalog made again on the pools left: writes go on.
    Settled,
}

impl HandoverState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pausing => "pausing",
            Self::Kept => "kept",
            Self::Settled => "settled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "pausing" => Self::Pausing,
            "kept" => Self::Kept,
            "settled" => Self::Settled,
            _ => return None,
        })
    }
}

/// A pool's leaving, as kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolHandover {
    pub pool: String,
    pub state: HandoverState,
    pub paused_at: SystemTime,
    pub updated_at: SystemTime,
    /// The catalog and the rules read before the pool left (the adapter's
    /// `move/settle` body, JSON).
    pub settle: Option<String>,
    /// The last step's error, kept until a step passes.
    pub error: Option<String>,
}

/// Port: the lake's moves.
#[async_trait::async_trait]
pub trait LakeMoves: Send + Sync {
    /// The newest move that was not aborted, if any.
    async fn latest(&self) -> Result<Option<LakeMove>, RepositoryError>;

    /// The newest move, aborted or not.
    async fn newest(&self) -> Result<Option<LakeMove>, RepositoryError>;

    /// A new move into `pool` (state planned); `None` when one is open or
    /// done already (nothing changed).
    async fn start(
        &self,
        pool: &str,
        by: &crate::domain::AdminId,
        at: SystemTime,
    ) -> Result<Option<LakeMove>, RepositoryError>;

    /// Keep `m`'s state, moments, error and progress, when it is still at
    /// `from`; `false` when it was not (another step moved it).
    async fn save(&self, m: &LakeMove, from: MoveState) -> Result<bool, RepositoryError>;

    /// The pool leaving now (not settled), if any.
    async fn handover(&self) -> Result<Option<PoolHandover>, RepositoryError>;

    /// The pool `pool` starts leaving (writes paused at `at`); `false` when
    /// another pool is leaving now.
    async fn start_handover(&self, pool: &str, at: SystemTime) -> Result<bool, RepositoryError>;

    /// Keep `h`'s state, settle and error, when it is still at `from`.
    async fn save_handover(
        &self,
        h: &PoolHandover,
        from: HandoverState,
    ) -> Result<bool, RepositoryError>;

    /// Whether the lake's writes pause now: a move's last moment, or a pool
    /// leaving. The platform's lake jobs and the backups' copies wait.
    async fn writes_paused(&self) -> Result<bool, RepositoryError> {
        let frozen = self.latest().await?;
        Ok(
            frozen.is_some_and(|m| m.state == MoveState::Frozen)
                || self.handover().await?.is_some(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(state: MoveState) -> LakeMove {
        LakeMove {
            id: "m".into(),
            pool: "p1".into(),
            state,
            started_at: SystemTime::UNIX_EPOCH,
            updated_at: SystemTime::UNIX_EPOCH,
            frozen_at: None,
            switched_at: None,
            error: None,
            progress: None,
        }
    }

    #[test]
    fn the_stage_follows_the_newest_move() {
        assert_eq!(MoveStage::of(None), MoveStage::None);
        for s in [
            MoveState::Planned,
            MoveState::Replicating,
            MoveState::Frozen,
        ] {
            assert_eq!(MoveStage::of(Some(&at(s))), MoveStage::Target("p1".into()));
            assert!(s.abortable() && s.open());
        }
        for s in [MoveState::Switched, MoveState::Done] {
            assert!(MoveStage::of(Some(&at(s))).moved());
            assert!(!s.abortable());
        }
        assert_eq!(
            MoveStage::of(Some(&at(MoveState::Aborted))),
            MoveStage::None
        );
    }

    #[test]
    fn every_state_reads_back() {
        for s in [
            MoveState::Planned,
            MoveState::Replicating,
            MoveState::Frozen,
            MoveState::Switched,
            MoveState::Done,
            MoveState::Aborted,
        ] {
            assert_eq!(MoveState::parse(s.as_str()), Some(s));
        }
        assert_eq!(MoveState::parse("x"), None);
    }
}
