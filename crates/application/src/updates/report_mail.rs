//! The emails a report triggers: a new version (once per version) and how
//! each attempt ended (once per outcome).

use super::{DaemonReport, UpdaterRow, UpdatesService};

impl UpdatesService {
    /// Announce what was not announced yet. What could not be sent is retried
    /// on the next report; without mail configured or without administrators
    /// with an email it counts as announced (it is not sent late).
    pub(super) async fn notify(&self, row: &UpdaterRow, report: &DaemonReport) {
        let Some((mail, admins)) = &self.notices else {
            return;
        };
        let new_available = report
            .available
            .as_ref()
            .filter(|a| !a.version.is_empty())
            .filter(|a| row.notified_available.as_deref() != Some(a.version.as_str()));
        let new_result = report
            .last
            .as_ref()
            .filter(|o| row.notified_result.as_deref() != Some(o.key().as_str()));
        if new_available.is_none() && new_result.is_none() {
            return;
        }
        let to = match admins.admin_emails().await {
            Ok(to) => to,
            Err(e) => {
                tracing::warn!("updates: could not read whom to notify: {e}");
                return;
            }
        };
        let can_send = mail.configured() && !to.is_empty();
        if let Some(available) = new_available {
            let sent = if can_send {
                let policy = Self::policy_of(row);
                let policy = self
                    .in_platform_zone(policy.clone())
                    .await
                    .unwrap_or(policy);
                let m = available.mail(&report.installed, &policy, to.clone());
                mail.send(&m).await
            } else {
                Ok(())
            };
            match sent {
                Ok(()) => {
                    let _ = self
                        .store
                        .mark_notified(Some(&available.version), None)
                        .await;
                }
                Err(e) => {
                    tracing::warn!("updates: could not announce the new version: {e}")
                }
            }
        }
        if let Some(outcome) = new_result {
            let sent = match outcome.mail(to) {
                Some(m) if can_send => mail.send(&m).await,
                _ => Ok(()),
            };
            match sent {
                Ok(()) => {
                    let _ = self.store.mark_notified(None, Some(&outcome.key())).await;
                }
                Err(e) => tracing::warn!("updates: could not announce the outcome: {e}"),
            }
        }
    }
}
