//! The advisor links' ports (decision 0098, ruling 1): the people's e-mails
//! from the platform's accounts, the audit of a link the core made by
//! itself, the sign-in that links a person again, and an account's
//! deletion that removes its link and offices (swept once at start for the
//! accounts deleted before).

use std::sync::Arc;
use std::time::SystemTime;

use auth_gateway::{AccountDeletedHook, AdminRepository, SessionService, SignInHook};
use domain::{AdminId, AuditEventType, AuditRepository, NewActionAudit};
use infrastructure::{PgAuditRepository, PgPool};
use quality::advisor_links::{Emails, LinkAudit, Linker};

/// The accounts' e-mails.
struct AccountEmails(Arc<dyn AdminRepository>);

#[async_trait::async_trait]
impl Emails for AccountEmails {
    async fn all(&self) -> Result<Vec<(String, String)>, String> {
        let accounts = self
            .0
            .list_accounts()
            .await
            .map_err(|e| format!("the accounts: {e:?}"))?;
        Ok(accounts
            .into_iter()
            .map(|a| (a.id.as_str().to_string(), a.email.as_str().to_string()))
            .collect())
    }

    async fn of(&self, account: &str) -> Result<Option<String>, String> {
        let found = self
            .0
            .find_by_id(&AdminId::new(account.to_string()))
            .await
            .map_err(|e| format!("an account: {e:?}"))?;
        Ok(found.map(|a| a.email.as_str().to_string()))
    }
}

/// A link made by the match: no person made it, so no account is the
/// actor; the resource is the person's link, never the code.
struct SystemAudit(Arc<dyn AuditRepository>);

#[async_trait::async_trait]
impl LinkAudit for SystemAudit {
    async fn relinked(&self, account: &str) -> Result<(), String> {
        self.0
            .record_action(&NewActionAudit {
                event_type: AuditEventType::ResourceChanged,
                admin_id: None,
                service_account: None,
                job_id: None,
                action: iam::catalog::MANAGE_USERS.to_string(),
                resource: format!("person/{account}/advisor"),
                ip: "core".to_string(),
                user_agent: None,
                occurred_at: SystemTime::now(),
            })
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Removed with its deleted account: the admin who deleted it is the
    /// actor (none when the sweep found it).
    async fn forgotten(&self, account: &str, what: &str, by: Option<&str>) -> Result<(), String> {
        self.0
            .record_action(&NewActionAudit {
                event_type: AuditEventType::ResourceDeleted,
                admin_id: by.map(|b| AdminId::new(b.to_string())),
                service_account: None,
                job_id: None,
                action: iam::catalog::MANAGE_USERS.to_string(),
                resource: format!("person/{account}/{what}"),
                ip: "core".to_string(),
                user_agent: None,
                occurred_at: SystemTime::now(),
            })
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// The linker over this installation's accounts and audit.
fn linker(pool: &PgPool, admins: Arc<dyn AdminRepository>) -> Arc<Linker> {
    Arc::new(Linker::new(
        pool.clone(),
        Arc::new(AccountEmails(admins)),
        Arc::new(SystemAudit(Arc::new(PgAuditRepository::new(pool.clone())))),
    ))
}

/// `sessions` linking each person again at sign-in, and the linker.
pub(crate) fn signing_in(
    pool: &PgPool,
    admins: Arc<dyn AdminRepository>,
    sessions: SessionService,
) -> (SessionService, Arc<Linker>) {
    let links = linker(pool, admins);
    let sessions = sessions.with_sign_in(Arc::new(SignInLinks(links.clone())));
    let sweep = links.clone();
    tokio::spawn(async move {
        match sweep.forget_gone().await {
            Ok(0) => {}
            Ok(gone) => tracing::info!(gone, "advisor links of deleted accounts removed"),
            Err(e) => tracing::warn!("advisor links of deleted accounts: {e}"),
        }
    });
    (sessions, links)
}

/// What removes a deleted account's advisor link and offices.
pub(crate) fn on_deleted(links: Arc<Linker>) -> Arc<dyn AccountDeletedHook> {
    Arc::new(DeletedLinks(links))
}

/// When an account is deleted, its link and offices go too; a failure is
/// logged (the sweep at the next start or directory page retries it).
struct DeletedLinks(Arc<Linker>);

#[async_trait::async_trait]
impl AccountDeletedHook for DeletedLinks {
    async fn deleted(&self, account: &AdminId, by: &AdminId) {
        if let Err(e) = self.0.forget(account.as_str(), Some(by.as_str())).await {
            tracing::warn!("advisor link of a deleted account: {e}");
        }
    }
}

/// At each sign-in, the person's link by e-mail again; a failure is
/// logged, never the sign-in's.
struct SignInLinks(Arc<Linker>);

#[async_trait::async_trait]
impl SignInHook for SignInLinks {
    async fn signed_in(&self, admin_id: &AdminId) {
        if let Err(e) = self.0.relink(admin_id.as_str()).await {
            tracing::warn!("advisor link at sign-in: {e}");
        }
    }
}
