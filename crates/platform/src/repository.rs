//! The persistence port of the platform.

use std::collections::HashMap;

use iam::Policy;

use crate::iam::{
    Group, GroupFields, NewServiceAccount, PrincipalKind, ServiceAccount, UserAccess,
};

/// A storage failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepositoryError {
    /// It does not exist.
    NotFound,
    /// It breaks a uniqueness or a reference (a repeated name).
    Conflict(String),
    /// Any other backend failure.
    Backend(String),
}

impl std::fmt::Display for RepositoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => f.write_str("not found"),
            Self::Conflict(m) => write!(f, "conflict: {m}"),
            Self::Backend(m) => write!(f, "storage error: {m}"),
        }
    }
}

impl std::error::Error for RepositoryError {}

type R<T> = Result<T, RepositoryError>;

/// Persistence of the IAM records.
#[async_trait::async_trait]
pub trait PlatformRepository: Send + Sync {
    // --- IAM: policies (ADR 0016) -------------------------------------------

    /// The custom policies (the managed ones live in `iam::managed`).
    async fn list_policies(&self) -> R<Vec<Policy>>;
    /// Create or replace a custom policy.
    async fn put_policy(&self, policy: &Policy) -> R<()>;
    /// Remove a custom policy and its attachments.
    async fn delete_policy(&self, name: &str) -> R<()>;
    /// Remove every attachment of a policy that is not stored here (a
    /// module's managed one, at its purge); how many.
    async fn detach_policy(&self, name: &str) -> R<u64>;
    /// How many principals each policy is attached to, by name.
    async fn policy_usage(&self) -> R<HashMap<String, i64>>;
    /// The policies attached to a principal.
    async fn attached(&self, kind: PrincipalKind, id: &str) -> R<Vec<String>>;
    /// Replace the policies attached to a principal (`NotFound` if it does
    /// not exist).
    async fn attach(&self, kind: PrincipalKind, id: &str, policies: &[String]) -> R<()>;
    /// The names of an account's policies: its own and its groups'.
    async fn account_policies(&self, admin_id: &str) -> R<Vec<String>>;
    /// Every account's policies and groups.
    async fn user_access(&self) -> R<Vec<UserAccess>>;

    // --- IAM: groups ---------------------------------------------------------

    async fn list_groups(&self) -> R<Vec<Group>>;
    /// `Conflict` if the name is taken.
    async fn create_group(&self, fields: &GroupFields) -> R<String>;
    async fn update_group(&self, id: &str, fields: &GroupFields) -> R<()>;
    async fn delete_group(&self, id: &str) -> R<()>;
    /// Replace the members added by hand (those from the directory stay).
    async fn set_group_members(&self, id: &str, admin_ids: &[String]) -> R<()>;

    // --- IAM: service accounts -----------------------------------------------

    /// Those of `owner`, or all of them.
    async fn list_service_accounts(&self, owner: Option<&str>) -> R<Vec<ServiceAccount>>;
    /// `Conflict` if the owner already has one with that name.
    async fn create_service_account(&self, account: &NewServiceAccount) -> R<String>;
    /// Remove it, if it is `owner`'s (or anyone's, with `None`).
    async fn delete_service_account(&self, id: &str, owner: Option<&str>) -> R<()>;
    /// One by its id, whoever's; `None` if there is no such one.
    async fn find_service_account(&self, id: &str) -> R<Option<ServiceAccount>>;
    /// A new token: the access key and the secret's hash replaced, so the
    /// old token is refused at once; if it is `owner`'s (or anyone's, with
    /// `None`). `NotFound` otherwise.
    async fn rotate_service_account(
        &self,
        id: &str,
        owner: Option<&str>,
        access_key: &str,
        secret_hash: &str,
    ) -> R<()>;
    /// Disable it (its token refused, kept with its policies) or enable it
    /// again, if it is `owner`'s (or anyone's, with `None`).
    async fn set_service_account_disabled(
        &self,
        id: &str,
        owner: Option<&str>,
        disabled: bool,
    ) -> R<()>;

    // --- Notices -----------------------------------------------------------

    /// The administrators' emails (the update notices).
    async fn admin_emails(&self) -> R<Vec<String>> {
        Ok(Vec::new())
    }
}
