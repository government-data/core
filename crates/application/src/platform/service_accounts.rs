//! Service accounts (ADR 0016; quality decision 0114, point 4): a token for
//! an integration, a script or an entity's ETL, owned by an account, doing
//! at most what its owner may and, with policies of its own, only what both
//! allow. Its token is shown once, when it is made or replaced.
//!
//! Who may touch one: its owner, or whoever holds `admin:ManagePolicies`;
//! never a service account's token (it would keep itself alive or make
//! others).

use chrono::{DateTime, Utc};
use domain::Role;
use iam::catalog::MANAGE_POLICIES;
use iam::Actor;
use platform::{NewServiceAccount, PrincipalKind, ServiceAccount};
use serde::Serialize;

use super::{require, PlatformError, PlatformService, R};

/// A service account just created or given a new token, with that token
/// (shown once).
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct CreatedServiceAccount {
    pub id: String,
    pub name: String,
    pub access_key: String,
    pub token: String,
}

impl std::fmt::Debug for CreatedServiceAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreatedServiceAccount")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("access_key", &self.access_key)
            .finish_non_exhaustive()
    }
}

/// Whose service accounts `actor` may see and touch: every one with
/// `admin:ManagePolicies`, else its own.
fn owner_scope(actor: &Actor) -> Option<&str> {
    (!actor.may(MANAGE_POLICIES)).then_some(actor.admin_id.as_str())
}

/// A service account's token may not manage service accounts.
fn by_a_person(actor: &Actor) -> R<()> {
    if actor.service_account.is_some() {
        Err(PlatformError::Forbidden)
    } else {
        Ok(())
    }
}

impl PlatformService {
    /// One's own, or every one with `admin:ManagePolicies`.
    pub async fn list_service_accounts(&self, actor: &Actor) -> R<Vec<ServiceAccount>> {
        Ok(self.repo.list_service_accounts(owner_scope(actor)).await?)
    }

    /// A service account for oneself: its token is shown only now. A service
    /// account cannot make others.
    pub async fn create_service_account(
        &self,
        actor: &Actor,
        name: &str,
        policies: &[String],
        expires_at: Option<DateTime<Utc>>,
    ) -> R<CreatedServiceAccount> {
        by_a_person(actor)?;
        let mint = self
            .tokens
            .as_ref()
            .ok_or_else(|| PlatformError::Internal("no token mint".into()))?;
        let name = name.trim();
        require(
            !name.is_empty() && name.chars().count() <= 100,
            "name",
            "between 1 and 100 characters",
        )?;
        if let Some(at) = expires_at {
            require(at > Utc::now(), "expires_at", "it has to be in the future")?;
        }
        self.known_policies(policies).await?;
        let minted = mint.mint();
        let id = self
            .repo
            .create_service_account(&NewServiceAccount {
                owner_id: actor.admin_id.clone(),
                name: name.to_string(),
                access_key: minted.access_key.clone(),
                secret_hash: minted.secret_hash,
                expires_at,
            })
            .await?;
        self.repo
            .attach(PrincipalKind::ServiceAccount, &id, policies)
            .await?;
        Ok(CreatedServiceAccount {
            id,
            name: name.to_string(),
            access_key: minted.access_key,
            token: minted.token,
        })
    }

    /// The one `id` as `actor` may touch it: `NotFound` when there is no
    /// such one or it is another's and `actor` may not manage policies;
    /// `Forbidden` for a token.
    pub async fn service_account_for(&self, actor: &Actor, id: &str) -> R<ServiceAccount> {
        by_a_person(actor)?;
        let found = self.repo.find_service_account(id).await?;
        match (found, owner_scope(actor)) {
            (Some(sa), Some(owner)) if sa.owner_id != owner => Err(PlatformError::NotFound),
            (Some(sa), _) => Ok(sa),
            (None, _) => Err(PlatformError::NotFound),
        }
    }

    /// A new token for one's own (or anyone's with `admin:ManagePolicies`):
    /// shown only now; the old one is refused at once. Its policies, expiry
    /// and state stay.
    pub async fn rotate_service_account(
        &self,
        actor: &Actor,
        id: &str,
    ) -> R<CreatedServiceAccount> {
        let sa = self.service_account_for(actor, id).await?;
        let mint = self
            .tokens
            .as_ref()
            .ok_or_else(|| PlatformError::Internal("no token mint".into()))?;
        let minted = mint.mint();
        self.repo
            .rotate_service_account(
                &sa.id,
                owner_scope(actor),
                &minted.access_key,
                &minted.secret_hash,
            )
            .await?;
        Ok(CreatedServiceAccount {
            id: sa.id,
            name: sa.name,
            access_key: minted.access_key,
            token: minted.token,
        })
    }

    /// Disable one (its token refused, kept with its policies) or enable it
    /// again. Answers the account as it was.
    pub async fn set_service_account_disabled(
        &self,
        actor: &Actor,
        id: &str,
        disabled: bool,
    ) -> R<ServiceAccount> {
        let sa = self.service_account_for(actor, id).await?;
        self.repo
            .set_service_account_disabled(&sa.id, owner_scope(actor), disabled)
            .await?;
        Ok(sa)
    }

    /// Remove one's own, or anyone's with `admin:ManagePolicies`; its token
    /// stops working at once. Answers the account removed.
    pub async fn delete_service_account(&self, actor: &Actor, id: &str) -> R<ServiceAccount> {
        let sa = self.service_account_for(actor, id).await?;
        self.repo
            .delete_service_account(&sa.id, owner_scope(actor))
            .await?;
        self.permissions_changed();
        Ok(sa)
    }

    /// The actor of a request a module's gate let through with the token of
    /// `service_account` (`/v1/iam/effective`): `None` when it is not a live
    /// service account of `owner_id` (gone, disabled, expired, another's).
    pub async fn service_account_actor(
        &self,
        owner_id: &str,
        role: &Role,
        service_account: &str,
    ) -> R<Option<Actor>> {
        match self.repo.find_service_account(service_account).await? {
            Some(sa) if sa.owner_id == owner_id && sa.is_live(Utc::now()) => {
                self.actor(owner_id, role, Some(&sa.id)).await.map(Some)
            }
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iam::{Permissions, Statement};

    fn person(id: &str, statements: Vec<Statement>) -> Actor {
        Actor::account(id, false, Permissions::from_statements(statements))
    }

    #[test]
    fn a_person_touches_their_own_and_a_policy_manager_every_one() {
        assert_eq!(owner_scope(&person("ana", vec![])), Some("ana"));
        let manager = person("root", vec![Statement::allow(&[MANAGE_POLICIES], &["*"])]);
        assert_eq!(owner_scope(&manager), None);
        assert_eq!(
            owner_scope(&Actor::account("adm", true, Permissions::default())),
            None
        );
    }

    #[test]
    fn a_token_never_manages_service_accounts() {
        let mut token = Actor::account("adm", true, Permissions::default());
        assert!(by_a_person(&token).is_ok());
        token.service_account = Some("sa1".into());
        assert!(matches!(by_a_person(&token), Err(PlatformError::Forbidden)));
    }
}
