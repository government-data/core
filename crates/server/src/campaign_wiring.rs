//! The campaigns' port to the platform's accounts (decision 0098, ruling
//! 7): who has an account and whether it is still pending, an invited
//! account for an advisor without one (the `user` role with the managed
//! `quality-advisor` policy, linked by its e-mail at once), and a fresh
//! activation link that the campaign's e-mail carries.

use std::collections::BTreeMap;
use std::sync::Arc;

use auth_gateway::{
    AccountStatus, AdminRepository, PasswordResetService, SessionService, DIRECTORY_USER_ROLE,
};
use domain::{AdminId, Email, Role};
use infrastructure::{PgPlatformRepository, PgPool};
use platform::{PlatformRepository, PrincipalKind};
use quality::advisor_links::Linker;
use quality::campaigns::accounts::{Account, Accounts};

/// The managed policy an invited advisor gets: `qd-advisor-es` within the
/// row filter, nothing else.
const ADVISOR_POLICY: &str = "quality-advisor";

struct PlatformAccounts {
    admins: Arc<dyn AdminRepository>,
    platform: Arc<dyn PlatformRepository>,
    resets: PasswordResetService,
    links: Arc<Linker>,
    /// The installation's public address, the activation links' base.
    link_base: String,
}

/// `sessions` linking each person again at sign-in, with the linker and
/// the accounts port over this installation's accounts and policies, and
/// what removes a deleted account's link and offices.
pub(crate) fn advisors(
    pool: &PgPool,
    admins: &Arc<dyn AdminRepository>,
    sessions: SessionService,
    resets: &PasswordResetService,
) -> (
    SessionService,
    crate::modules::Advisors,
    Arc<dyn auth_gateway::AccountDeletedHook>,
) {
    let (sessions, links) = crate::advisor_wiring::signing_in(pool, admins.clone(), sessions);
    let accounts: Arc<dyn Accounts> = Arc::new(PlatformAccounts {
        admins: admins.clone(),
        platform: Arc::new(PgPlatformRepository::new(pool.clone())),
        resets: resets.clone(),
        links: links.clone(),
        link_base: crate::config::public_url_from_env(),
    });
    crate::campaign_notifier::spawn(pool, accounts.clone(), resets.mail_slot());
    let deleted = crate::advisor_wiring::on_deleted(links.clone());
    (sessions, (links, accounts), deleted)
}

#[async_trait::async_trait]
impl Accounts for PlatformAccounts {
    async fn by_email(&self) -> Result<BTreeMap<String, Account>, String> {
        let all = self
            .admins
            .list_accounts()
            .await
            .map_err(|e| format!("the accounts: {e:?}"))?;
        Ok(all
            .into_iter()
            .map(|a| {
                let account = Account {
                    id: a.id.as_str().to_string(),
                    pending: a.status == AccountStatus::Pending,
                };
                (a.email.as_str().to_lowercase(), account)
            })
            .collect())
    }

    async fn invite(&self, email: &str) -> Result<String, String> {
        let email = Email::parse(email).map_err(|e| format!("an e-mail: {e}"))?;
        let role = Role::parse(DIRECTORY_USER_ROLE).map_err(|e| format!("the role: {e:?}"))?;
        let id = self
            .admins
            .create_invited(&email, None, &role)
            .await
            .map_err(|e| format!("an invited account: {e:?}"))?;
        self.platform
            .attach(PrincipalKind::User, id.as_str(), &[ADVISOR_POLICY.into()])
            .await
            .map_err(|e| format!("the advisor policy: {e:?}"))?;
        if let Err(e) = self.links.relink(id.as_str()).await {
            tracing::warn!("an invited advisor's link: {e}");
        }
        Ok(id.as_str().to_string())
    }

    async fn activation_link(&self, account: &str, next: &str) -> Result<Option<String>, String> {
        let id = AdminId::new(account.to_string());
        let found = self
            .admins
            .find_by_id(&id)
            .await
            .map_err(|e| format!("an account: {e:?}"))?;
        if !found.is_some_and(|a| a.password_hash.is_pending_activation()) {
            return Ok(None);
        }
        self.resets
            .activation_link(&id, &self.link_base, Some(next))
            .await
            .map(Some)
            .map_err(|e| e.to_string())
    }

    fn mail_configured(&self) -> bool {
        self.resets.mail_configured()
    }
}
