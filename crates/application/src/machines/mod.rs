//! The installation's machines (decisions 0029 and 0066): join tokens, the
//! pending → approved → draining → retired flow, and the serial of the
//! certificate each one uses. Every issue, use and refusal is audited; the
//! token, and its hash, never are.
//!
//! The model and the ports are `auth_gateway`'s (`MachineRegistry`,
//! `JoinTokenMint`): `infrastructure` implements them, and it cannot see this
//! crate.

mod alerts;
mod audit;
mod calling;
mod install;
mod install_files;
mod join;
mod lake;
mod lake_data;
mod lake_drbd;
mod lake_drbd_rollback;
mod lake_drbd_rollback_point;
mod lake_keys;
mod lake_layers;
mod lake_main;
mod lake_move;
mod lake_move_drive;
mod lake_notices;
mod lake_pool_handover;
mod lake_pool_out;
mod lake_pool_reload;
mod lake_pools;
mod lake_rebalance;
mod lake_replica;
mod lake_replication;
mod lake_stores;
mod lake_sync;
mod lake_users;
mod lake_warehouse;
mod lifecycle;
mod recover;
mod registry;
mod renew;
mod renew_requests;
mod series;

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use auth_gateway::domain::machine::is_label;
use auth_gateway::{
    is_join_token, CertificateSigner, JoinTokenMint, Machine, MachineRegistry, MachineRole,
    MachineSessions, MachineState, NewJoinToken, RedeemRefusal,
};
use domain::{AdminId, AuditRepository, Clock, RepositoryError};

pub use alerts::{AlertsApplied, AlertsError, DeliveredAlert};
pub use audit::Origin;
pub use calling::Acceptance;
pub use install::{normal_serial, InstallError, Installed};
pub use install_files::{InstallFileError, JoinCommand, LakeFiles, NodeBinary, LAKE_KIT_SUMS};
pub use join::Joined;
pub use lake::{LakeCheckError, LAKE_CHECK_TTL, LAKE_GATE_ROLES, LAKE_ROLES};
pub use lake_data::{bucket_views, DataBucketError, DataBucketView, DataBucketsView};
pub use lake_drbd::{
    is_floating_address, reported_disk_state, reported_sync_percent, LakeDrbdError,
    LakeDrbdNodeView, LakeDrbdView, Master,
};
pub use lake_drbd_rollback_point::{rollback_candidate, RollbackAction, RollbackPath};
pub use lake_main::{lake_gate_url, main_lake_machine, MainLakeState};
pub use lake_move::MoveError;
pub use lake_move_drive::{FREEZE_GRACE, FREEZE_LIMIT};
pub use lake_notices::LAKE_NOTICES_EVERY;
pub use lake_pool_out::{LakePoolView, LakePoolsView, PoolOutError, PoolPhase};
pub use lake_pools::{
    machine_revision, waiting_text, MOVE_ROLE_VALUE, MOVE_TARGETS_VALUE, PEER_BIND_VALUE,
    POOLS_VALUE, REMOVED_VALUE, WAITING_VALUE,
};
pub use lake_rebalance::{spread, RebalancePoolView, RebalanceView, REBALANCE_THRESHOLD};
pub use lake_replica::ReplicaState;
pub use lake_replication::{Lakes, ReplicationReadiness, ReplicationStatus, RECONCILER};
pub use lake_stores::{store_bucket, valid_store, StoreOutcome, StoreState, MAX_STORES};
pub use lake_sync::{ReplicaSync, REPLICATED};
pub use lake_users::{query_engine_keys, QUERY_ENGINE_ACCESS_KEY, QUERY_ENGINE_SECRET_KEY};
use lifecycle::done;
pub use recover::{
    recovery_message, RecoverError, RecoverRequest, DEFAULT_RECOVER_GRACE, MAX_RECOVER_GRACE,
    RECOVER_NONCE_TTL,
};
pub use registry::{RegistryCaller, RegistryOutcome};
pub use renew::{RenewError, Renewed};
pub use renew_requests::{renewal_followed, RENEW_REQUEST_LIFETIME};
pub use series::MachineMetrics;

/// How long a join token can be used (0029).
pub const JOIN_TOKEN_TTL: Duration = Duration::from_secs(3600);

/// A join token, shown once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedJoinToken {
    pub token: String,
    pub role: MachineRole,
    pub expires_at: SystemTime,
    /// The node a lake pool's token is for: only a machine of that name
    /// joins with it, so the command names it.
    pub node: Option<String>,
}

/// Why a machine could not join.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JoinError {
    /// The token is unknown, used or expired: one answer for the three.
    Refused,
    /// The name is not lowercase letters, digits and hyphens, 1 to 63.
    InvalidName,
    /// A machine that is not retired has the name.
    NameTaken,
    /// The token is a lake pool node's and the name is not that node's.
    NodeName,
    /// The signing request is not one the CA signs, or the name cannot be
    /// a certificate's.
    InvalidRequest,
    /// The installation has no CA: nothing can join.
    Unavailable,
    Backend(String),
}

/// Why a change to machines did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachinesError {
    /// A pool or a serial out of form.
    Invalid(&'static str),
    NotFound,
    /// Not allowed from the state the machine is in.
    NotAllowed(MachineState),
    /// The installation has no CA: a join token could not be redeemed.
    Unavailable,
    /// A lake machine whose pool is in the lake: its pool is decommissioned
    /// and removed first (core decision 0108).
    InLakePool,
    /// A lake machine whose disk is still a DRBD node of the lake: it is
    /// removed from the lake first (core decision 0109).
    InLakeDrbd,
    Backend(String),
}

impl From<RepositoryError> for MachinesError {
    fn from(e: RepositoryError) -> Self {
        Self::Backend(e.to_string())
    }
}

impl From<RepositoryError> for JoinError {
    fn from(e: RepositoryError) -> Self {
        Self::Backend(e.to_string())
    }
}

/// The machines' use cases.
#[derive(Clone)]
pub struct MachinesService {
    registry: Arc<dyn MachineRegistry>,
    mint: Arc<dyn JoinTokenMint>,
    audit: Arc<dyn AuditRepository>,
    clock: Arc<dyn Clock>,
    /// The installation's CA; without it no token is issued and none joins.
    signer: Option<Arc<dyn CertificateSigner>>,
    /// The machines' sessions on the queue's PostgreSQL, ended at retiring.
    sessions: Option<Arc<dyn MachineSessions>>,
    /// The lake's gate's passes, shared by every clone.
    lake: Arc<lake::LakePasses>,
    /// The passes of the gates themselves, as askers.
    lake_gates: Arc<lake::LakePasses>,
    /// The files a new machine is installed with, and where it is.
    install: Option<install_files::Install>,
    /// The lakes' root keys, handed to their machines once approved and
    /// sent to the main lake's adapter to replicate.
    lake_keys: Option<Arc<dyn auth_gateway::LakeRootKeyStore>>,
    pool_plans: Option<Arc<dyn auth_gateway::PoolPlans>>,
    /// The lake's data buckets and the modules' claims on them.
    data_buckets: Option<Arc<dyn auth_gateway::LakeDataBuckets>>,
    layers: Option<Arc<dyn auth_gateway::LakeLayersStore>>,
    /// The lake's move into pools (core decision 0110), and what the lake
    /// check read of it last.
    lake_moves: Option<Arc<dyn auth_gateway::LakeMoves>>,
    move_gate: lake_move::SharedMoveGate,
    /// The lake's DRBD nodes and floating address (decision 0109).
    lake_drbd: Option<Arc<dyn auth_gateway::LakeDrbdStore>>,
    /// The lakes' adapters.
    lake_api: Option<Arc<dyn crate::lake::LakeAdmins>>,
    /// Where the main lake answers when set (`LAKE_ENDPOINT`); without it,
    /// its approved machine's gate.
    main_lake: Option<String>,
    /// The replication into the replica: its adapter, state and warehouses.
    replication: Option<lake_replication::Replication>,
    /// The machines' active alerts, as Grafana delivers them.
    alerts: Option<Arc<dyn auth_gateway::MachineAlertStore>>,
    /// The machines' series, read from Mimir for their charts.
    series: Option<Arc<dyn auth_gateway::MachineSeries>>,
    /// The nonces of expired machines' recoveries, and their grace (0099).
    recovery: Arc<recover::Recovery>,
    /// The lake's long work in the bell (decision 0113, slice 3), and what
    /// was written last per key (only changes are written).
    notifications: Option<Arc<dyn domain::notifications::NotificationStore>>,
    lake_sent: Arc<lake_notices::Sent>,
}

/// Why a lake operation of the machines' use cases did not run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LakeAdminError {
    /// The application has no lake adapter or store for it.
    Unavailable,
    Backend(String),
}

impl std::fmt::Debug for MachinesService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MachinesService").finish_non_exhaustive()
    }
}

impl MachinesService {
    pub fn new(
        registry: Arc<dyn MachineRegistry>,
        mint: Arc<dyn JoinTokenMint>,
        audit: Arc<dyn AuditRepository>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            registry,
            mint,
            audit,
            clock,
            signer: None,
            sessions: None,
            lake: Arc::default(),
            lake_gates: Arc::default(),
            install: None,
            lake_keys: None,
            pool_plans: None,
            data_buckets: None,
            layers: None,
            lake_moves: None,
            move_gate: Arc::default(),
            lake_drbd: None,
            lake_api: None,
            main_lake: None,
            replication: None,
            alerts: None,
            series: None,
            recovery: Arc::default(),
            notifications: None,
            lake_sent: Arc::default(),
        }
    }

    /// With the machines' sessions on the queue, which retiring ends.
    pub fn with_sessions(mut self, sessions: Arc<dyn MachineSessions>) -> Self {
        self.sessions = Some(sessions);
        self
    }

    /// With the installation's CA, which signs the certificates of the
    /// machines that join.
    pub fn with_signer(mut self, signer: Arc<dyn CertificateSigner>) -> Self {
        self.signer = Some(signer);
        self
    }

    /// Whether machines can join: the installation has a CA.
    pub fn can_join(&self) -> bool {
        self.signer.is_some()
    }

    /// A token for one machine of `role` to join, for an hour; never for
    /// the application VM's role, which does not join. Only its hash is
    /// stored; the token is returned here and never again. Refused without
    /// a CA, as such a token could not be redeemed.
    pub async fn issue_join_token(
        &self,
        role: MachineRole,
        by: &AdminId,
        origin: &Origin,
    ) -> Result<IssuedJoinToken, MachinesError> {
        self.issue_token_for(role, None, None, by, origin).await
    }

    /// A token for `role`, of the lake pool `pool` and its node `node` if
    /// given ([`Self::issue_lake_pool_token`]).
    pub(super) async fn issue_token_for(
        &self,
        role: MachineRole,
        pool: Option<String>,
        node: Option<String>,
        by: &AdminId,
        origin: &Origin,
    ) -> Result<IssuedJoinToken, MachinesError> {
        if !self.can_join() {
            return Err(MachinesError::Unavailable);
        }
        if !role.joins() {
            return Err(MachinesError::Invalid("role"));
        }
        let token = self
            .mint
            .mint()
            .ok_or_else(|| MachinesError::Backend("no random bytes for a join token".into()))?;
        let now = self.clock.now();
        let expires_at = now + JOIN_TOKEN_TTL;
        let id = self
            .registry
            .issue_token(&NewJoinToken {
                token_hash: self.mint.hash(&token),
                role,
                pool,
                node: node.clone(),
                created_by: by.clone(),
                expires_at,
            })
            .await?;
        self.record(audit::token_issued(&id, role, by, origin, now))
            .await?;
        Ok(IssuedJoinToken {
            token,
            role,
            expires_at,
            node,
        })
    }

    /// A machine joins with its token: it is made `pending` with the
    /// token's role and pool, and the token is used up. Used, unknown and
    /// expired tokens get the same [`JoinError::Refused`].
    pub async fn redeem(
        &self,
        token: &str,
        machine_name: &str,
        origin: &Origin,
    ) -> Result<Machine, JoinError> {
        let now = self.clock.now();
        let refuse = |reason, error| self.refuse(machine_name, reason, error, origin, now);
        if !is_label(machine_name) {
            return Err(refuse("invalid-name", JoinError::InvalidName).await);
        }
        if !is_join_token(token) {
            return Err(refuse("token", JoinError::Refused).await);
        }
        let hash = self.mint.hash(token);
        match self.registry.redeem(&hash, machine_name, now).await? {
            Ok(machine) => {
                self.record(audit::join_used(&machine, origin, now)).await?;
                Ok(machine)
            }
            Err(RedeemRefusal::Token) => Err(refuse("token", JoinError::Refused).await),
            Err(RedeemRefusal::NameTaken) => Err(refuse("name-taken", JoinError::NameTaken).await),
            Err(RedeemRefusal::NodeName) => Err(refuse("node-name", JoinError::NodeName).await),
        }
    }

    /// A refusal is audited, and answered whether or not it could be.
    async fn refuse(
        &self,
        machine_name: &str,
        reason: &'static str,
        error: JoinError,
        origin: &Origin,
        now: SystemTime,
    ) -> JoinError {
        let event = audit::join_refused(machine_name, reason, origin, now);
        if let Err(e) = self.record(event).await {
            tracing::error!(error = %e, "a refused join could not be audited");
        }
        error
    }

    /// Every machine, for Settings → Machines.
    pub async fn list(&self) -> Result<Vec<Machine>, MachinesError> {
        Ok(self.registry.list().await?)
    }

    async fn record(&self, event: domain::NewActionAudit) -> Result<(), RepositoryError> {
        self.audit.record_action(&event).await.map(|_| ())
    }
}

#[cfg(test)]
mod tests;
