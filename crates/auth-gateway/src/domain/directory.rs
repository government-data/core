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
    /// `Ok(Some(user))` when the password is right, `Ok(None)` when the
    /// account does not exist or the password is wrong (indistinguishable on
    /// purpose), `Err` when the directory could not be reached or queried.
    async fn authenticate(
        &self,
        login: &str,
        password: &str,
    ) -> Result<Option<DirectoryUser>, DirectoryError>;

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
