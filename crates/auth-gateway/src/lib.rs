//! The authentication gateway: signing people in — with a password, the
//! company directory or an external OAuth/OIDC provider — and keeping their
//! sessions. Embedded in each installation's server today; the same crate is
//! meant to run on its own as the cloud's identity provider.
//!
//! Layered like the rest of the backend: [`domain`] holds the model and the
//! ports, which `infrastructure` implements.

pub mod app;
pub mod domain;
pub mod http;

pub use self::app::{
    AccessError, AccountDeletedHook, AdminAccess, AuditService, AuthenticatedSession, BeginOutcome,
    BootstrapError, BootstrapOutcome, BootstrapService, CompleteOutcome, CreatedUser,
    DirectoryLogin, DirectorySlot, IssuedSession, LoginError, LoginRequest, LoginService,
    MailLoader, MailNotice, MailSlot, MailTone, Mailer, NewUser, OAuthAuthenticatedAdmin,
    OAuthLoginService, OutgoingMail, PasswordResetService, RecheckReport, ResetError, SessionError,
    SessionPolicySlot, SessionService, SessionStatus, SignInHook, SignOutHook, UserChanges,
    UsersError, UsersService, ACTIVATION_FORM_PATH, ACTIVATION_TTL, ASSIGNABLE_ROLES,
    DIRECTORY_USER_ROLE, REJECTED, RESET_FORM_PATH,
};
pub use self::app::{
    AuthorizationServer, AuthorizeOutcome, AuthorizeRequest, ClientChange, ModuleClients,
    ModuleClientsError, ModuleClientsRequest, SignedInCredential, TokenError, TokenRequest,
    TokenResponse, CORE_CLIENT,
};
pub use self::domain::{
    check_plan, layout, FormedPool, LakeLayout, LayoutPool, PlanRefusal, PoolPlan, PoolPlans,
    Waiting,
};
pub use self::domain::{
    covers, is_internal_bucket, may_be_data_bucket, valid_prefix, Claimed, DataBucket, DataClaim,
    LakeDataBuckets, Unmarked,
};
pub use self::domain::{
    drbd_layout, drbd_spec, is_lake_node, next_node_id, reported_disk_bytes, reported_role,
    reported_up, DrbdLayout, DrbdNode, DrbdNodeState, DrbdPeer, DrbdSpec, LakeDrbdStore,
    DRBD_REPORT_FRESH, MAX_LAKE_NODE_ID, TIEBREAKER_NODE_ID,
};
pub use self::domain::{
    is_join_token, CertificateSigner, CertificateTerm, JobSubject, JobUserKind, JoinTokenMint,
    Machine, MachineChange, MachineId, MachineRegistry, MachineRole, MachineState, NewJoinToken,
    RedeemRefusal, RenewalStand, RevokedBefore, RevokedCertificate, SignedCertificate,
    SigningRefusal, DOLT_NAME, JOIN_TOKEN_LEN, JOIN_TOKEN_PREFIX, LAKE_ADMIN_PREFIX,
    LAKE_GATE_PREFIX, LAKE_NAME, LOKI_PREFIX, MIMIR_PREFIX, TRINO_PREFIX,
};
pub use self::domain::{
    layer_catalogs, may_hold_layers, LakeLayersStore, LayersBucket, LayersMarked,
};
pub use self::domain::{
    parse_service_token, AccountStatus, AccountSummary, AdminAccount, AdminRepository,
    AuthorizeParams, CsrfToken, DirectoryAccounts, DirectoryAnswer, DirectoryAuthenticator,
    DirectoryEntry, DirectoryError, DirectoryRefusal, DirectorySession, DirectoryUser,
    ExchangeRequest, IpLockoutStore, LinkedIdentity, LockoutPolicy, LockoutState, NewAdmin,
    OAuthError, OAuthIdentity, OAuthIdentityRepository, OAuthProvider, OAuthSecretGenerator,
    ParsedToken, PasswordHash, PasswordHashError, PasswordHasher, PasswordPolicy,
    PasswordPolicyError, PasswordRequirement, PasswordResetStore, PendingAuthStore,
    PendingAuthorization, PkcePair, ProfilePicture, ProviderId, ResetTokenGenerator,
    ServicePrincipal, ServiceTokens, Session, SessionPolicy, SessionRepository, SessionToken,
    SessionTokenGenerator,
};
pub use self::domain::{
    reported_apart, reported_connected_to, reported_connections, reported_mounted, DrbdRollback,
};
pub use self::domain::{
    AccountPolicies, ActionHolder, AuthorizationCode, AuthorizationCodeStore, ClientAuth, ClientId,
    ClientIdError, ClientSettings, HeldStatements, ListedApp, ModuleClient, OidcClient,
    OidcClientRegistry, PreviousSecret, RoleClaim, RoleValue, SigningAlg, TokenSigner,
};
pub use self::domain::{
    AlertChange, AlertKey, AlertSeverity, FiringAlert, MachineAlertStore, ALERTING_HEARTBEAT,
};
pub use self::domain::{
    CertificateReader, MachineCertificate, MachineSessions, MACHINE_ORGANIZATION,
};
pub use self::domain::{
    Draft, DraftKey, DraftKeyError, DraftStore, DRAFT_KEY_MAX, DRAFT_MAX_BYTES, DRAFT_TTL,
};
pub use self::domain::{
    HandoverState, LakeMove, LakeMoves, MoveStage, MoveState, PoolHandover, POOL_NODES,
};
pub use self::domain::{
    InstallFile, InstallFiles, Lake, LakeRootKeyStore, LakeRootKeys, MAIN_POOL,
};
pub use self::domain::{
    Line, MachineCharts, MachineSeries, SeriesRange, SeriesUnavailable, SeriesWindow,
};
pub use self::domain::{
    ReplicationOutcome, ReplicationStateStore, ReplicationStep, WarehouseState, Warehouses,
    REPLICATION_PROXY_PORT, REPLICA_RETENTION_DAYS, SOURCE_NONCURRENT_DAYS,
};
