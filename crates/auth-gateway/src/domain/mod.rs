//! The identity model and its ports: value objects plus the traits the
//! `infrastructure` crate implements (argon2, Postgres, LDAP, OIDC). Pure, as
//! the `domain` crate is — no web framework, no database driver.
//!
//! The shared kernel ([`AdminId`], [`Email`], [`Role`], [`RepositoryError`],
//! [`Clock`]) stays in `domain`, since audit and orchestration name it too;
//! it is re-exported here so this layer reads as one model.

pub mod auth;
pub mod directory;
pub mod drafts;
pub mod job_subject;
pub mod lake_data_buckets;
pub mod lake_drbd;
pub mod lake_drbd_rollback;
pub mod lake_layers;
pub mod lake_move;
pub mod lake_replication;
pub mod lake_topology;
pub mod machine;
pub mod machine_alerts;
pub mod machine_certificate;
pub mod machine_install;
pub mod machine_series;
pub mod machine_sessions;
pub mod module_client;
pub mod oauth;
pub mod password_reset;
pub mod provider;
pub mod return_path;
pub mod service_tokens;
pub mod session;

pub use ::domain::{AdminId, Clock, Email, EmailError, RepositoryError, Role, RoleError};
pub use auth::{
    AccountStatus, AccountSummary, AdminAccount, AdminRepository, IpLockoutStore, LockoutPolicy,
    LockoutState, NewAdmin, PasswordHash, PasswordHashError, PasswordHasher, PasswordPolicy,
    PasswordPolicyError, PasswordRequirement, ProfilePicture,
};
pub use directory::{
    DirectoryAccounts, DirectoryAnswer, DirectoryAuthenticator, DirectoryEntry, DirectoryError,
    DirectoryRefusal, DirectorySession, DirectoryUser,
};
pub use drafts::{
    Draft, DraftKey, DraftKeyError, DraftStore, DRAFT_KEY_MAX, DRAFT_MAX_BYTES, DRAFT_TTL,
};
pub use job_subject::{InvalidJobSubject, JobSubject, JobUserKind};
pub use lake_data_buckets::{
    covers, is_internal_bucket, may_be_data_bucket, valid_prefix, Claimed, DataBucket, DataClaim,
    LakeDataBuckets, Unmarked,
};
pub use lake_drbd::{
    drbd_layout, drbd_spec, is_lake_node, next_node_id, reported_disk_bytes, reported_role,
    reported_up, DrbdLayout, DrbdNode, DrbdNodeState, DrbdPeer, DrbdSpec, LakeDrbdStore,
    DRBD_REPORT_FRESH, MAX_LAKE_NODE_ID, TIEBREAKER_NODE_ID,
};
pub use lake_drbd_rollback::{
    reported_apart, reported_connected_to, reported_connections, reported_mounted, DrbdRollback,
};
pub use lake_layers::{
    layer_catalogs, may_hold_layers, LakeLayersStore, LayersBucket, LayersMarked,
};
pub use lake_move::{
    HandoverState, LakeMove, LakeMoves, MoveStage, MoveState, PoolHandover, POOL_NODES,
};
pub use lake_replication::{
    ReplicationOutcome, ReplicationStateStore, ReplicationStep, WarehouseState, Warehouses,
    REPLICATION_PROXY_PORT, REPLICA_RETENTION_DAYS, SOURCE_NONCURRENT_DAYS,
};
pub use lake_topology::{
    check_plan, layout, FormedPool, LakeLayout, LayoutPool, PlanRefusal, PoolPlan, PoolPlans,
    Waiting,
};
pub use machine::{
    is_join_token, CertificateSigner, CertificateTerm, JoinTokenMint, Machine, MachineChange,
    MachineId, MachineRegistry, MachineRole, MachineState, NewJoinToken, RedeemRefusal,
    RenewalStand, RevokedBefore, RevokedCertificate, SignedCertificate, SigningRefusal, DOLT_NAME,
    JOIN_TOKEN_LEN, JOIN_TOKEN_PREFIX, LAKE_ADMIN_PREFIX, LAKE_GATE_PREFIX, LAKE_NAME, LOKI_PREFIX,
    MIMIR_PREFIX, TRINO_PREFIX,
};
pub use machine_alerts::{
    AlertChange, AlertKey, AlertSeverity, FiringAlert, MachineAlertStore, ALERTING_HEARTBEAT,
};
pub use machine_certificate::{CertificateReader, MachineCertificate, MACHINE_ORGANIZATION};
pub use machine_install::{
    InstallFile, InstallFiles, Lake, LakeRootKeyStore, LakeRootKeys, MAIN_POOL,
};
pub use machine_series::{
    Line, MachineCharts, MachineSeries, SeriesRange, SeriesUnavailable, SeriesWindow,
};
pub use machine_sessions::MachineSessions;
pub use module_client::{
    ActionHolder, HeldStatements, ModuleClient, PreviousSecret, RoleClaim, RoleValue,
};
pub use oauth::{
    AuthorizeParams, ExchangeRequest, LinkedIdentity, OAuthError, OAuthIdentity,
    OAuthIdentityRepository, OAuthProvider, OAuthSecretGenerator, PendingAuthStore,
    PendingAuthorization, PkcePair, ProviderId,
};
pub use password_reset::{PasswordResetStore, ResetTokenGenerator};
pub use provider::{
    AccountPolicies, AuthorizationCode, AuthorizationCodeStore, ClientAuth, ClientId,
    ClientIdError, ClientSettings, ListedApp, OidcClient, OidcClientRegistry, SigningAlg,
    TokenSigner,
};
pub use service_tokens::{
    parse_token as parse_service_token, ParsedToken, ServicePrincipal, ServiceTokens,
};
pub use session::{
    CsrfToken, Session, SessionPolicy, SessionRepository, SessionToken, SessionTokenGenerator,
};
