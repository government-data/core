//! The machine's side of the role backups (quality-sdk decision 0020,
//! point 3, ruling of 2026-11-30): every minute, beside the registry round
//! of hours, it asks `GET /internal/machines/role-backups` with its
//! certificate what it has still to dump, does each ([`super::dump`]) and
//! reports at `PUT /internal/machines/role-backups/{module}/{id}`. A dump an
//! earlier run left interrupted is recovered first, whether or not the core
//! still asks.

use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;

use super::{Asked, Disk, Outcome, Project};
use crate::api::CallError;
use crate::cert::Credentials;
use crate::restart::identity;
use crate::store::FileStore;

/// How often the machine asks.
pub const ASK_EVERY: Duration = Duration::from_secs(60);

/// The core's two routes, presenting the machine's certificate.
#[async_trait]
pub trait BackupGate: Send + Sync {
    /// What the machine has still to dump.
    async fn pending(&self, identity: &Credentials, ca: &str) -> Result<Vec<Asked>, CallError>;
    /// The outcome of `module`'s request `id`: `false` when the core no
    /// longer holds it (404).
    async fn report(
        &self,
        identity: &Credentials,
        ca: &str,
        module: &str,
        id: &str,
        outcome: &Outcome,
    ) -> Result<bool, CallError>;
}

/// The report's body: names, sizes and digests, or why it failed.
pub fn report_body(outcome: &Outcome) -> serde_json::Value {
    match outcome {
        Outcome::Checked(volumes) => json!({
            "state": "checked",
            "volumes": volumes.iter().map(|v| json!({
                "volume": v.volume, "bytes": v.bytes, "sha256": v.sha256,
            })).collect::<Vec<_>>(),
        }),
        Outcome::Failed(error) => json!({ "state": "failed", "error": error }),
    }
}

/// One round: recover, ask, dump each and report. How many were reported.
pub async fn round(
    store: &FileStore,
    gate: &dyn BackupGate,
    project: &dyn Project,
    disk: &dyn Disk,
    root: &Path,
) -> Result<usize, String> {
    super::recover(project, root).await;
    let (identity, ca) = identity(store)?;
    let asked = match gate.pending(&identity, &ca).await {
        Ok(asked) => asked,
        // Not approved, or a core without the route: nothing to dump.
        Err(CallError::Rejected(403 | 404) | CallError::Refused) => return Ok(0),
        Err(e) => return Err(format!("role backups: {e}")),
    };
    let mut reported = 0;
    for a in &asked {
        if !super::plain(&a.module) || !super::plain(&a.id) {
            tracing::warn!("a role backup's request with names it cannot use: skipped");
            continue;
        }
        tracing::info!(module = %a.module, id = %a.id, "a role backup is asked");
        let outcome = super::dump(project, disk, root, a).await;
        match &outcome {
            Outcome::Checked(v) => {
                tracing::info!(module = %a.module, volumes = v.len(), "dumped and checked")
            }
            Outcome::Failed(why) => {
                tracing::error!(module = %a.module, "role backup failed: {why}")
            }
        }
        match gate
            .report(&identity, &ca, &a.module, &a.id, &outcome)
            .await
        {
            Ok(true) => reported += 1,
            Ok(false) => tracing::info!(module = %a.module, "the core no longer holds the request"),
            Err(e) => tracing::warn!(module = %a.module, "the report, again next round: {e}"),
        }
    }
    Ok(reported)
}

#[cfg(test)]
#[path = "poll_tests.rs"]
mod tests;
