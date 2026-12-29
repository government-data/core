//! The installation's updates.

use iam::catalog::{CONFIGURE, LOAD_CONFIGURATION, MANAGE_UPDATES};
use iam::Actor;

use super::{PlatformError, PlatformService, R};

fn updates_error(e: crate::UpdatesError) -> PlatformError {
    match e {
        crate::UpdatesError::Invalid(field, e) => PlatformError::Invalid(format!("{field}: {e}")),
        crate::UpdatesError::Conflict(e) => PlatformError::Conflict(e),
        crate::UpdatesError::Unavailable(e) => PlatformError::Internal(e),
    }
}

impl PlatformService {
    /// The installation's updates (administrators only). `None` without the
    /// service (development).
    pub async fn updates(&self, actor: &Actor) -> R<Option<crate::UpdatesView>> {
        Self::require(actor, MANAGE_UPDATES)?;
        let Some(updates) = &self.updates else {
            return Ok(None);
        };
        updates
            .view()
            .await
            .map(Some)
            .map_err(PlatformError::Internal)
    }

    pub async fn set_update_policy(&self, actor: &Actor, policy: crate::UpdatePolicy) -> R<()> {
        Self::require(actor, MANAGE_UPDATES)?;
        let updates = self.updates_on_premise()?;
        updates
            .set_policy(&actor.admin_id, policy)
            .await
            .map_err(updates_error)
    }

    /// "Update now": the host daemon takes it on its next round.
    pub async fn request_update(&self, actor: &Actor) -> R<crate::UpdateRequest> {
        Self::require(actor, MANAGE_UPDATES)?;
        let updates = self.updates_on_premise()?;
        updates
            .request_now(&actor.admin_id)
            .await
            .map_err(updates_error)
    }

    /// The platform's time zone, for everyone signed in (decision 0079):
    /// UTC when it was never saved, or without the updates' store or when
    /// it cannot be read.
    pub async fn platform_timezone(&self) -> String {
        let Some(updates) = &self.updates else {
            return schedule_core::timezone_or_utc(None);
        };
        updates.platform_timezone().await.unwrap_or_else(|e| {
            tracing::warn!("the platform's time zone: {e}");
            schedule_core::timezone_or_utc(None)
        })
    }

    /// The updates notice on top of every view: everyone sees the maintenance
    /// (what is run now runs when it ends); administrators, a new version, one
    /// that rolled back, or a critical state.
    pub async fn update_notice(&self, actor: &Actor) -> Option<serde_json::Value> {
        let updates = self.updates.as_ref()?;
        if let Ok(Some(m)) = updates.active().await {
            return Some(serde_json::json!({ "kind": "maintenance", "reason": m.reason }));
        }
        if !actor.may(MANAGE_UPDATES) {
            return None;
        }
        let view = updates.view().await.ok()?;
        let r = &view.report;
        if r.phase == "critical" {
            return Some(serde_json::json!({ "kind": "critical" }));
        }
        let recent =
            |o: &crate::updates::Outcome| (chrono::Utc::now() - o.at) < chrono::Duration::days(3);
        if let Some(last) = r.last.as_ref().filter(|o| recent(o)) {
            if matches!(last.kind.as_str(), "rolled_back" | "restored") {
                return Some(serde_json::json!({
                    "kind": "rolled_back", "version": last.version, "from": last.from,
                }));
            }
        }
        // The installed version withdrawn, or past its support (sdk
        // decision 0029): said before a new version, with where to go.
        if let Some(s) = r.support.as_ref().filter(|s| s.warns()) {
            if r.phase == "prepared" || r.phase == "idle" {
                return Some(serde_json::json!({
                    "kind": "unsupported",
                    "status": s.status,
                    "version": r.installed,
                    "reason": s.reason,
                    "until": s.until,
                    "update_to": s.update_to,
                }));
            }
        }
        let available = r.available.as_ref().filter(|a| !a.version.is_empty())?;
        (r.phase == "prepared" || r.phase == "idle").then(|| {
            serde_json::json!({
                "kind": "available",
                "version": available.version,
                "mode": view.policy.mode,
                "failed": r.failed.contains(&available.version),
                "urgent": available.urgent,
            })
        })
    }

    /// A configuration release uploaded, or a seed asked, from Settings →
    /// Entity configuration (decision 0114): only with
    /// `admin:LoadConfiguration`, which no wildcard and not the `admin`
    /// role grant. Queued for the agent, in memory.
    pub fn queue_config_order(
        &self,
        actor: &Actor,
        order: crate::NewConfigOrder,
    ) -> R<crate::ConfigOrderView> {
        Self::require(actor, LOAD_CONFIGURATION)?;
        self.updates_on_premise()?
            .queue_config_order(order, &actor.admin_id, chrono::Utc::now())
            .map_err(updates_error)
    }

    /// The orders of Settings → Entity configuration, newest first: for
    /// whoever may load a release or configure the installation.
    pub fn config_orders(&self, actor: &Actor) -> R<Vec<crate::ConfigOrderView>> {
        if !(actor.may(LOAD_CONFIGURATION) || actor.may(CONFIGURE)) {
            return Err(PlatformError::Forbidden);
        }
        Ok(self
            .updates
            .as_ref()
            .map(|u| u.config_orders(chrono::Utc::now()))
            .unwrap_or_default())
    }

    fn updates_on_premise(&self) -> R<&crate::UpdatesService> {
        self.updates
            .as_ref()
            .ok_or_else(|| PlatformError::Conflict(texts::tr!("app.platform.notUpdatedHere")))
    }
}
