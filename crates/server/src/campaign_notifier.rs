//! The campaigns' e-mails (decision 0098, rulings 5 and 6): every half
//! minute the notifier queues what is due and sends what is queued, at
//! most `QUALITY_CAMPAIGN_MAILS_PER_MINUTE` a minute (30 by default),
//! through the installation's mail (Settings → Mail: SMTP or Graph),
//! each e-mail HTML and plain text from the same blocks. Each outcome is
//! audited as the core's, with no person as its actor.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use auth_gateway::{MailNotice, MailSlot, MailTone, REJECTED};
use domain::{AuditEventType, AuditRepository, NewActionAudit};
use infrastructure::{PgAuditRepository, PgPool};
use quality::campaigns::accounts::Accounts;
use quality::campaigns::digest::Digest;
use quality::campaigns::sender::{CampaignMail, MailFailure, Notifier, SendAudit};
use uuid::Uuid;

use crate::config::{env_value, public_url_from_env};

/// How often the notifier looks for work.
const EVERY: Duration = Duration::from_secs(30);
/// The e-mails a minute when `QUALITY_CAMPAIGN_MAILS_PER_MINUTE` is unset.
const PER_MINUTE: u32 = 30;

/// The installation's mail, a digest rendered as a notice.
struct SlotMail(MailSlot);

/// A digest as both parts of an e-mail.
fn rendered(d: &Digest) -> auth_gateway::OutgoingMail {
    MailNotice::new(MailTone::Info, d.title.clone())
        .badge(d.badge.clone())
        .prose(d.paragraphs.join("\n\n"))
        .facts(d.facts.clone())
        .action(d.button.0.clone(), d.button.1.clone())
        .footer(d.footer.clone())
        .mail(vec![d.to.clone()], d.subject.clone())
}

#[async_trait::async_trait]
impl CampaignMail for SlotMail {
    async fn send(&self, d: &Digest) -> Result<(), MailFailure> {
        if !self.0.configured() {
            return Err(MailFailure::Unavailable);
        }
        self.0.send(&rendered(d)).await.map_err(|e| {
            if e.starts_with(REJECTED) {
                MailFailure::Rejected
            } else {
                // The mailer's text may name the address: not logged.
                MailFailure::Failed
            }
        })
    }
}

/// Each outcome under the campaign: `campaign/<id>/<outcome>/<who>`.
struct CoreAudit(PgAuditRepository);

#[async_trait::async_trait]
impl SendAudit for CoreAudit {
    async fn delivered(&self, campaign: Uuid, who: &str, outcome: &str) -> Result<(), String> {
        self.0
            .record_action(&NewActionAudit {
                event_type: AuditEventType::ResourceChanged,
                admin_id: None,
                service_account: None,
                job_id: None,
                // The campaign runs under its steward's approval.
                action: "quality:ApproveRules".to_string(),
                resource: format!("campaign/{campaign}/{outcome}/{who}"),
                ip: "core".to_string(),
                user_agent: None,
                occurred_at: SystemTime::now(),
            })
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

fn per_minute() -> u32 {
    env_value("QUALITY_CAMPAIGN_MAILS_PER_MINUTE")
        .and_then(|v| v.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(PER_MINUTE)
}

/// Starts the notifier on this runtime.
pub(crate) fn spawn(pool: &PgPool, accounts: Arc<dyn Accounts>, mail: MailSlot) {
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let notifier = Notifier {
        pool: pool.clone(),
        accounts,
        mail: Arc::new(SlotMail(mail)),
        audit: Arc::new(CoreAudit(PgAuditRepository::new(pool.clone()))),
        link_base: public_url_from_env(),
        per_minute: per_minute(),
    };
    rt.spawn(async move {
        loop {
            if let Err(e) = notifier.tick(chrono::Utc::now()).await {
                tracing::warn!("campaign notifier: {e}");
            }
            tokio::time::sleep(EVERY).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_digest_renders_both_parts_with_its_button() {
        let d = Digest {
            to: "a@example.com".into(),
            subject: "Asunto".into(),
            badge: "Campaña".into(),
            title: "Diciembre".into(),
            paragraphs: vec!["Uno.".into(), "Dos.".into()],
            facts: vec![("Puntaje".into(), "90,0 (ámbar)".into())],
            button: ("Ver".into(), "https://qd.example.com/d".into()),
            footer: "Pie.".into(),
        };
        let mail = rendered(&d);
        assert_eq!(mail.to, ["a@example.com"]);
        assert!(mail.text.contains("Dos.") && mail.text.contains("https://qd.example.com/d"));
        let html = mail.html.unwrap();
        assert!(html.contains(r#"href="https://qd.example.com/d""#));
        assert!(html.contains("90,0 (ámbar)"));
    }
}
