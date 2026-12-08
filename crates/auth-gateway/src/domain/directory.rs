//! Ports for signing in against a corporate directory (LDAP / Active
//! Directory).
//!
//! A directory account never has a local password: the directory verifies the
//! credentials ([`DirectoryAuthenticator`]), and the local `admin_users` row is
//! created or refreshed on each successful sign-in ([`DirectoryAccounts`]) with
//! the [`PasswordHash::directory_managed`] marker in place of a hash. Local
//! accounts (the bootstrap admin, a break-glass account) keep working with
//! argon2 alongside.
//!
//! [`PasswordHash::directory_managed`]: crate::domain::PasswordHash::directory_managed

use crate::domain::{AdminAccount, AdminId, Email, RepositoryError, Role};

/// What the directory says about a person who just proved their password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryUser {
    /// The directory's login name (`sAMAccountName` or `uid`).
    pub username: String,
    /// The person's email, used as the local account key.
    pub email: Email,
    /// Display name (`displayName` / `cn`), if the directory has one.
    pub display_name: Option<String>,
    /// Full DNs of the groups the person belongs to (`memberOf`).
    pub groups: Vec<String>,
    /// The person's own DN, kept on the account so their sessions can be
    /// checked against the directory again ([`DirectoryAuthenticator::lookup`]).
    pub dn: String,
}

/// Why the directory refused someone whose password is right. Active
/// Directory only says so after checking the password (bind errors 530–533,
/// 701, 773), so telling the person does not reveal the account to whoever
/// does not know it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectoryRefusal {
    /// The account is disabled (`data 533`).
    Disabled,
    /// The account expired (`data 701`).
    Expired,
    /// The password expired or must be changed before signing in
    /// (`data 532`, `data 773`): the person changes it in Windows first.
    PasswordChange,
    /// Not allowed at this time or from here (`data 530`, `data 531`).
    Restricted,
    /// The directory accepted them, but none of their groups grants anything
    /// here (no admin group, no group bound in Areas and access).
    NoAccess,
}

impl DirectoryRefusal {
    /// The API's error code for it.
    pub fn code(self) -> &'static str {
        match self {
            Self::Disabled => "directory_account_disabled",
            Self::Expired => "directory_account_expired",
            Self::PasswordChange => "directory_password_change",
            Self::Restricted => "directory_account_restricted",
            Self::NoAccess => "directory_no_access",
        }
    }
}

/// What the directory answered to a sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectoryAnswer {
    /// The password is right and the account may sign in.
    User(DirectoryUser),
    /// No such person, or a wrong password (indistinguishable on purpose).
    Invalid,
    /// The password is right but the directory does not let them in.
    Refused(DirectoryRefusal),
}

/// What the directory says now about a person who signed in before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryEntry {
    /// Full DNs of their groups (`memberOf`).
    pub groups: Vec<String>,
    /// `false` when the account is disabled or expired (Active Directory's
    /// `userAccountControl` and `accountExpires`).
    pub active: bool,
}

/// A directory account with a session open here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectorySession {
    pub id: AdminId,
    /// Its DN, as the last sign-in saw it.
    pub dn: String,
    /// Its global role now.
    pub role: Role,
}

/// Why the directory could not answer (distinct from "wrong password").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryError(pub String);

impl std::fmt::Display for DirectoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "directory unavailable: {}", self.0)
    }
}

impl std::error::Error for DirectoryError {}

/// Port: verify credentials against the directory.
#[async_trait::async_trait]
pub trait DirectoryAuthenticator: Send + Sync {
    /// The person, when the password is right; `Invalid` when the account
    /// does not exist or the password is wrong (indistinguishable on
    /// purpose); `Refused` when the password is right but the directory does
    /// not let them in; `Err` when it could not be reached or queried.
    async fn authenticate(
        &self,
        login: &str,
        password: &str,
    ) -> Result<DirectoryAnswer, DirectoryError>;

    /// The entry at `dn` as the service account reads it now: `Ok(None)`
    /// when it no longer exists, `Err` when the directory could not answer
    /// (or cannot look people up: then nothing is changed).
    async fn lookup(&self, dn: &str) -> Result<Option<DirectoryEntry>, DirectoryError> {
        let _ = dn;
        Err(DirectoryError(
            "this directory cannot look people up".into(),
        ))
    }
}

/// Port: the local side of a directory sign-in.
#[async_trait::async_trait]
pub trait DirectoryAccounts: Send + Sync {
    /// Whether any of `groups` grants access to anything in this application.
    /// A directory user with none of them is refused, so an employee who was
    /// never given access cannot even open an empty session.
    async fn grants_access(&self, groups: &[String]) -> Result<bool, RepositoryError>;

    /// Create the local account for `user`, or refresh its email, display name
    /// and role, returning it.
    async fn upsert(
        &self,
        user: &DirectoryUser,
        role: &Role,
    ) -> Result<AdminAccount, RepositoryError>;

    /// Re-derive the account's group-based permissions from `groups`.
    async fn sync_groups(&self, id: &AdminId, groups: &[String]) -> Result<(), RepositoryError>;

    /// The directory accounts (with a known DN) that have a session open.
    async fn signed_in(&self) -> Result<Vec<DirectorySession>, RepositoryError>;

    /// Change the account's global role, and that of its open sessions.
    async fn set_role(&self, id: &AdminId, role: &Role) -> Result<(), RepositoryError>;

    /// End every session of the account.
    async fn sign_out(&self, id: &AdminId) -> Result<(), RepositoryError>;
}
