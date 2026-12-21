//! Authentication audit trail: the model and port for recording — and later
//! querying — every significant auth event.
//!
//! Following the same hexagonal discipline as the `auth-gateway` crate's
//! domain: pure value objects and a port ([`AuditRepository`]) the
//! `infrastructure` layer implements. No event ever carries a password or a
//! session/CSRF token — see [`NewAuditEvent`] for exactly what a record may
//! hold.

use std::time::SystemTime;

use crate::{AdminId, AuditFilter, EngineRead, NewSilverRead, NewViewAudit, ViewShown};

/// An opaque identifier for a stored audit event.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AuditId(String);

impl AuditId {
    /// Wrap an identifier string.
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// The identifier as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for AuditId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The kind of event recorded.
///
/// A closed set, matching exactly the events this codebase can actually emit
/// today — `login_succeeded`/`login_failed`/`locked_out` (from
/// `auth_gateway::LoginService`) and `logged_out` (from
/// `auth_gateway::SessionRepository::delete`'s caller). Refresh and
/// password changes join this set once those features exist; adding a variant
/// here is the only change their audit hook needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuditEventType {
    /// A login attempt succeeded.
    LoginSucceeded,
    /// A login attempt failed — wrong password or no such account
    /// (indistinguishable by design; see `auth_gateway::LoginError`).
    LoginFailed,
    /// A login attempt was rejected because the account or IP is locked out.
    LockedOut,
    /// A session was revoked via logout.
    LoggedOut,
    /// Someone asked for a password-reset email (whether or not the account
    /// exists — `admin_id` is set only when it does).
    PasswordResetRequested,
    /// A password was changed through a reset link.
    PasswordResetCompleted,
    /// An external sign-in identity (Google, Entra ID, ...) was linked to the
    /// account.
    OAuthLinked,
    /// An external sign-in identity was unlinked from the account.
    OAuthUnlinked,
    /// An admin created an account (`email_attempted` is the new account's).
    UserCreated,
    /// An admin sent an account its activation link again.
    ActivationSent,
    /// An admin deleted an account (`email_attempted` is the deleted one's).
    UserDeleted,
    /// An admin changed an account's name, role or area permissions
    /// (`email_attempted` is the changed one's).
    UserUpdated,
    /// Someone created a module's resource under an IAM action
    /// ([`NewActionAudit`]: `action`, `resource`).
    ResourceCreated,
    /// Someone changed a module's resource, not its secrets.
    ResourceChanged,
    /// Someone changed a resource's secrets: recorded as changed, never
    /// their value (decision 0026).
    SecretsChanged,
    /// Someone deleted a module's resource.
    ResourceDeleted,
    /// Someone started a run by hand (_Run now_, decision 0035).
    RunStarted,
    /// Someone approved a draft of the catalog (decision 0021).
    DraftApproved,
    /// A job was given credentials (a source's, or its warehouse's): for
    /// which job, to which machine (decision 0030, point 3).
    CredentialsIssued,
    /// Someone read a dataset's records with their values (a rule's test,
    /// decisions 0019 and 0043): who, which records' resource.
    RecordsViewed,
    /// Someone issued a token for a machine to join (decision 0029): who,
    /// for which role and pool. Never the token nor its hash.
    JoinTokenIssued,
    /// A machine joined with a token: the machine, its role.
    JoinTokenUsed,
    /// A join was refused (a token unknown, used or expired, or a name
    /// taken): the name it asked for, and why in `action`.
    JoinTokenRefused,
    /// Someone approved a pending machine (decision 0066, point 1).
    MachineApproved,
    /// Someone started draining a machine.
    MachineDraining,
    /// Someone retired a machine: its certificate is refused from then on.
    MachineRetired,
    /// A retired machine's sessions on the queue were ended, or could not
    /// be (decision 0066, point 4): how many, or `failed`, in `action`.
    MachineSessionsEnded,
    /// A machine was given a certificate (decision 0066): the machine, never
    /// the certificate.
    CertificateIssued,
    /// A machine's certificate was refused at renewal (unknown, replaced,
    /// retired, of another role) or its request was bad: why in `action`.
    CertificateRefused,
    /// A machine's certificate was revoked (sdk decision 0034, amendment of
    /// 2026-12-10): replaced on the spot by the installer, or named by a
    /// restore (the recovery kit's); its serial in `action`. The gates that
    /// check certificates without the core refuse it once their revocation
    /// list reaches them.
    CertificateRevoked,
    /// A machine's certificate newer than the one it was recorded with was
    /// taken back as its own (user's ruling of 2026-12-14): after a restore
    /// of a database copied before its last renewal. `adopt:<recorded
    /// serial>:<new serial>` in `action`.
    CertificateAdopted,
    /// Retired (decision 0077): never written again, kept so the rows
    /// already stored still read and their chain still hashes. Trino's
    /// coordinator asked whether it may restart (decision 0066, point 9):
    /// the jobs that use Trino held (`trino:held`), or not, as jobs or
    /// queries were running (`trino:busy`).
    TrinoHeld,
    /// Retired (decision 0077), as [`Self::TrinoHeld`]. The hold of Trino's
    /// jobs ended by its coordinator (`trino:released`), or found already
    /// expired by itself (`trino:expired`).
    TrinoReleased,
    /// The application VM's agent asked whether Dolt may restart (decision
    /// 0066, point 11): the catalog held (`dolt:held`), or not, as an
    /// operation or a statement was running (`dolt:busy`).
    DoltHeld,
    /// Dolt's hold ended by the agent (`dolt:released`), or found already
    /// expired by itself (`dolt:expired`).
    DoltReleased,
    /// The update agent's machine asked for an update now, for a person on
    /// the server (decision 0086): the machine, on `platform/updates`.
    UpdateRequested,
    /// The update agent added a module (quality-sdk decision 0009): its
    /// version and outcome, on `module/<name>`.
    ModuleAdded,
    /// The update agent removed a module.
    ModuleRemoved,
    /// The update agent began purging a module: recorded before anything
    /// is deleted.
    ModulePurgeStarted,
    /// The update agent purged a module: its data deleted after a backup.
    ModulePurged,
    /// The update agent issued new values of a module's secrets, never the
    /// values.
    ModuleSecretsRotated,
    /// A module's OIDC client registered, from the agent's call.
    ModuleClientRegistered,
    /// A module's OIDC client changed (a new secret says "changed", never
    /// its value or hash), or enabled again.
    ModuleClientChanged,
    /// A module's OIDC client disabled: no code, no token.
    ModuleClientDisabled,
    /// A module's OIDC client deleted by its purge.
    ModuleClientDeleted,
    /// An entity's configuration release received from the update agent
    /// (decision 0096): its version, tag, commit, SHA-256, repository and
    /// the operator who applied it on the machine.
    ConfigurationReceived,
    /// A configuration release refused: its version and reason class.
    ConfigurationRefused,
    /// A configuration release landed on `main` (an empty catalog's) or as
    /// a draft: its version and the commit.
    ConfigurationLanded,
    /// A configuration release's dashboards imported by their module: its
    /// version, the module and how many.
    ConfigurationDashboards,
    /// A person's query read a dataset's silver tables through Trino, as
    /// the engine reported it (decision 0089's amendment): the person, the
    /// dataset, the query's id and the statement's digest, never its text.
    SilverRead,
    /// Someone made a service account (ADR 0016; quality decision 0114):
    /// `admin_id` who, `service_account` its id, `resource`
    /// `service-account/<owner id>/<name>`, `action` its access key. Never
    /// the token nor its hash.
    ServiceAccountCreated,
    /// Someone gave a service account a new token (the old one refused at
    /// once): its new access key in `action`.
    ServiceAccountRotated,
    /// Someone disabled a service account: its token refused until enabled.
    ServiceAccountDisabled,
    /// Someone enabled a disabled service account again.
    ServiceAccountEnabled,
    /// Someone removed a service account: its token refused from then on.
    ServiceAccountDeleted,
}

impl AuditEventType {
    /// The stable string form persisted to storage.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::LoginSucceeded => "login_succeeded",
            Self::LoginFailed => "login_failed",
            Self::LockedOut => "locked_out",
            Self::LoggedOut => "logged_out",
            Self::PasswordResetRequested => "password_reset_requested",
            Self::PasswordResetCompleted => "password_reset_completed",
            Self::OAuthLinked => "oauth_linked",
            Self::OAuthUnlinked => "oauth_unlinked",
            Self::UserCreated => "user_created",
            Self::ActivationSent => "activation_sent",
            Self::UserDeleted => "user_deleted",
            Self::UserUpdated => "user_updated",
            Self::ResourceCreated => "resource_created",
            Self::ResourceChanged => "resource_changed",
            Self::SecretsChanged => "secrets_changed",
            Self::ResourceDeleted => "resource_deleted",
            Self::RunStarted => "run_started",
            Self::DraftApproved => "draft_approved",
            Self::CredentialsIssued => "credentials_issued",
            Self::RecordsViewed => "records_viewed",
            Self::JoinTokenIssued => "join_token_issued",
            Self::JoinTokenUsed => "join_token_used",
            Self::JoinTokenRefused => "join_token_refused",
            Self::MachineApproved => "machine_approved",
            Self::MachineDraining => "machine_draining",
            Self::MachineRetired => "machine_retired",
            Self::MachineSessionsEnded => "machine_sessions_ended",
            Self::CertificateIssued => "certificate_issued",
            Self::CertificateRefused => "certificate_refused",
            Self::CertificateRevoked => "certificate_revoked",
            Self::CertificateAdopted => "certificate_adopted",
            Self::TrinoHeld => "trino_held",
            Self::DoltHeld => "dolt_held",
            Self::DoltReleased => "dolt_released",
            Self::UpdateRequested => "update_requested",
            Self::ModuleAdded => "module_added",
            Self::ModuleRemoved => "module_removed",
            Self::ModulePurgeStarted => "module_purge_started",
            Self::ModulePurged => "module_purged",
            Self::ModuleSecretsRotated => "module_secrets_rotated",
            Self::ModuleClientRegistered => "module_client_registered",
            Self::ModuleClientChanged => "module_client_changed",
            Self::ModuleClientDisabled => "module_client_disabled",
            Self::ModuleClientDeleted => "module_client_deleted",
            Self::ConfigurationReceived => "configuration_received",
            Self::ConfigurationRefused => "configuration_refused",
            Self::ConfigurationLanded => "configuration_landed",
            Self::ConfigurationDashboards => "configuration_dashboards",
            Self::TrinoReleased => "trino_released",
            Self::SilverRead => "silver_read",
            Self::ServiceAccountCreated => "service_account_created",
            Self::ServiceAccountRotated => "service_account_rotated",
            Self::ServiceAccountDisabled => "service_account_disabled",
            Self::ServiceAccountEnabled => "service_account_enabled",
            Self::ServiceAccountDeleted => "service_account_deleted",
        }
    }

    /// Parse the string form written by [`Self::as_str`].
    pub fn parse(raw: &str) -> Result<Self, AuditEventTypeError> {
        Ok(match raw {
            "login_succeeded" => Self::LoginSucceeded,
            "login_failed" => Self::LoginFailed,
            "locked_out" => Self::LockedOut,
            "logged_out" => Self::LoggedOut,
            "password_reset_requested" => Self::PasswordResetRequested,
            "password_reset_completed" => Self::PasswordResetCompleted,
            "oauth_linked" => Self::OAuthLinked,
            "oauth_unlinked" => Self::OAuthUnlinked,
            "user_created" => Self::UserCreated,
            "activation_sent" => Self::ActivationSent,
            "user_deleted" => Self::UserDeleted,
            "user_updated" => Self::UserUpdated,
            "resource_created" => Self::ResourceCreated,
            "resource_changed" => Self::ResourceChanged,
            "secrets_changed" => Self::SecretsChanged,
            "resource_deleted" => Self::ResourceDeleted,
            "run_started" => Self::RunStarted,
            "draft_approved" => Self::DraftApproved,
            "credentials_issued" => Self::CredentialsIssued,
            "records_viewed" => Self::RecordsViewed,
            "join_token_issued" => Self::JoinTokenIssued,
            "join_token_used" => Self::JoinTokenUsed,
            "join_token_refused" => Self::JoinTokenRefused,
            "machine_approved" => Self::MachineApproved,
            "machine_draining" => Self::MachineDraining,
            "machine_retired" => Self::MachineRetired,
            "machine_sessions_ended" => Self::MachineSessionsEnded,
            "certificate_issued" => Self::CertificateIssued,
            "certificate_refused" => Self::CertificateRefused,
            "certificate_revoked" => Self::CertificateRevoked,
            "certificate_adopted" => Self::CertificateAdopted,
            "trino_held" => Self::TrinoHeld,
            "dolt_held" => Self::DoltHeld,
            "dolt_released" => Self::DoltReleased,
            "update_requested" => Self::UpdateRequested,
            "module_added" => Self::ModuleAdded,
            "module_removed" => Self::ModuleRemoved,
            "module_purge_started" => Self::ModulePurgeStarted,
            "module_purged" => Self::ModulePurged,
            "module_secrets_rotated" => Self::ModuleSecretsRotated,
            "module_client_registered" => Self::ModuleClientRegistered,
            "module_client_changed" => Self::ModuleClientChanged,
            "module_client_disabled" => Self::ModuleClientDisabled,
            "module_client_deleted" => Self::ModuleClientDeleted,
            "configuration_received" => Self::ConfigurationReceived,
            "configuration_refused" => Self::ConfigurationRefused,
            "configuration_landed" => Self::ConfigurationLanded,
            "configuration_dashboards" => Self::ConfigurationDashboards,
            "trino_released" => Self::TrinoReleased,
            "silver_read" => Self::SilverRead,
            "service_account_created" => Self::ServiceAccountCreated,
            "service_account_rotated" => Self::ServiceAccountRotated,
            "service_account_disabled" => Self::ServiceAccountDisabled,
            "service_account_enabled" => Self::ServiceAccountEnabled,
            "service_account_deleted" => Self::ServiceAccountDeleted,
            other => return Err(AuditEventTypeError::Unknown(other.to_string())),
        })
    }
}

impl std::fmt::Display for AuditEventType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A stored audit event's type string did not match any known
/// [`AuditEventType`] — a data-integrity fault, since every write goes
/// through [`AuditEventType::as_str`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuditEventTypeError {
    /// The raw value read back from storage.
    Unknown(String),
}

impl std::fmt::Display for AuditEventTypeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unknown(raw) => write!(f, "unknown audit event type {raw:?}"),
        }
    }
}

impl std::error::Error for AuditEventTypeError {}

/// A stored audit event, as the repository hands it back for display.
#[derive(Debug, Clone)]
pub struct AuditEvent {
    /// The event's own id.
    pub id: AuditId,
    /// What happened.
    pub event_type: AuditEventType,
    /// The admin this event concerns, once one is known. `None` for a login
    /// failure against an email that matches no account.
    pub admin_id: Option<AdminId>,
    /// The email address submitted, for login events — kept even when it
    /// matched no account, since that is exactly the case `admin_id` cannot
    /// identify. Never a password.
    pub email_attempted: Option<String>,
    /// The client IP the request arrived from.
    pub ip: String,
    /// The client's `User-Agent` header, if it sent one.
    pub user_agent: Option<String>,
    /// When the event happened.
    pub occurred_at: SystemTime,
    /// The IAM action and the resource, for an event done under one.
    pub action: Option<String>,
    pub resource: Option<String>,
    /// The job, for credentials issued to one.
    pub job_id: Option<String>,
    /// The service account it came with, or the machine.
    pub service_account: Option<String>,
    /// Who did it, as read (decision 0092): the account's display name,
    /// else its email, else the service account.
    pub actor: Option<String>,
    /// A view's reason and shape (decision 0069); `None` before it.
    pub view: Option<ViewShown>,
    /// A read through the query engine (`silver_read`); `None` otherwise.
    pub read: Option<EngineRead>,
    /// The request it was written in (`x-request-id`), the same id as that
    /// request's log lines; `None` outside a request and before it.
    pub request_id: Option<String>,
}

/// A new audit event to persist.
///
/// Deliberately has no field for a password, a session token, or a CSRF
/// token — there is nowhere in this type to put one, which is what makes "no
/// sensitive data in the audit trail" a property of the type rather than a
/// convention callers must remember.
#[derive(Debug, Clone)]
pub struct NewAuditEvent {
    /// What happened.
    pub event_type: AuditEventType,
    /// The admin this event concerns, once one is known.
    pub admin_id: Option<AdminId>,
    /// The email address submitted, for login events.
    pub email_attempted: Option<String>,
    /// The client IP the request arrived from.
    pub ip: String,
    /// The client's `User-Agent` header, if it sent one.
    pub user_agent: Option<String>,
    /// When the event happened.
    pub occurred_at: SystemTime,
}

/// A new audit event of something done under an IAM action on a resource
/// (decision 0026: the audit log grows from administration to quality).
/// Like [`NewAuditEvent`], it has nowhere to put a value or a secret.
#[derive(Debug, Clone)]
pub struct NewActionAudit {
    pub event_type: AuditEventType,
    /// Who did it; of a service account, its owner. `None` for a machine.
    pub admin_id: Option<AdminId>,
    /// The service account it came with, or the machine (its client id).
    pub service_account: Option<String>,
    /// The job it was for, if any.
    pub job_id: Option<String>,
    /// The IAM action (`quality:ManageSources`); for credentials issued, the
    /// job's kind (`job:extract`).
    pub action: String,
    /// What it was done on (`source/core`).
    pub resource: String,
    pub ip: String,
    pub user_agent: Option<String>,
    pub occurred_at: SystemTime,
}

/// Port: persistence for the audit trail.
///
/// Implemented by a Postgres adapter in `infrastructure`. Recording is
/// best-effort from the caller's point of view — a delivery-layer caller logs
/// (rather than fails the request) if `record` itself errors, since an outage
/// in the audit store must never block a real login or logout.
#[async_trait::async_trait]
pub trait AuditRepository: Send + Sync {
    /// Persist a new audit event.
    async fn record(&self, event: &NewAuditEvent) -> Result<AuditId, crate::RepositoryError>;

    /// Persist an event of something done under an IAM action.
    async fn record_action(
        &self,
        event: &NewActionAudit,
    ) -> Result<AuditId, crate::RepositoryError>;

    /// Persist a view of values with its reason and shape (decision 0069).
    /// Refused unless the store says otherwise.
    async fn record_view(&self, _event: &NewViewAudit) -> Result<AuditId, crate::RepositoryError> {
        Err(crate::RepositoryError::Backend(
            "views are not recorded".into(),
        ))
    }

    /// Persist a person's read of silver as the engine reported it
    /// (decision 0089's amendment): `None` when that query's read of that
    /// dataset is already recorded. Refused unless the store says otherwise.
    async fn record_silver_read(
        &self,
        _read: &NewSilverRead,
    ) -> Result<Option<AuditId>, crate::RepositoryError> {
        Err(crate::RepositoryError::Backend(
            "reads of silver are not recorded".into(),
        ))
    }

    /// The most recent events, newest first, capped at `limit`.
    async fn list_recent(&self, limit: u32) -> Result<Vec<AuditEvent>, crate::RepositoryError>;

    /// The events `filter` keeps, newest first, capped at `limit` (decision
    /// 0092). Refused unless the store says otherwise.
    async fn list(
        &self,
        _filter: &AuditFilter,
        _limit: u32,
    ) -> Result<Vec<AuditEvent>, crate::RepositoryError> {
        Err(crate::RepositoryError::Backend(
            "the audit log is not filtered here".into(),
        ))
    }
}

#[cfg(test)]
#[path = "audit_tests.rs"]
mod tests;
