//! Every credential a job gets is recorded first in the audit log, for
//! which job and to which machine (decision 0030): a credential that cannot
//! be recorded is not given.

use async_trait::async_trait;
use axum::http::{HeaderMap, StatusCode};
use uuid::Uuid;

/// Where credentials issued to jobs are recorded (the audit log, 0026).
#[async_trait]
pub trait IssueLog: Send + Sync {
    /// `machine` (its client id, from `ip`) got credentials for `resource`
    /// (`source/core`, `warehouse/<bucket>`) for the `kind` job `job`.
    async fn issued(
        &self,
        job: Uuid,
        kind: &str,
        machine: &str,
        ip: &str,
        resource: &str,
    ) -> Result<(), String>;
}

/// Records that `client` gets credentials for `resource`;
/// without the log, or if it fails, they are not given.
pub(crate) async fn record(
    log: Option<&dyn IssueLog>,
    job: Uuid,
    kind: &str,
    client: &str,
    headers: &HeaderMap,
    resource: &str,
) -> Result<(), StatusCode> {
    // The caller's address as the proxy saw it.
    let ip = headers
        .get("x-forwarded-for")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.split(',').next())
        .map_or("unknown", str::trim);
    let log = log.ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    log.issued(job, kind, client, ip, resource)
        .await
        .map_err(|e| {
            tracing::error!("recording credentials: {e}");
            StatusCode::SERVICE_UNAVAILABLE
        })
}
