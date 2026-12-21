//! HTTP boundary for the audit trail: a read-only, admin-only endpoint the
//! admin panel's audit view (bead authapp-c418dc) queries.
//!
//! Holds no business logic — [`AuditService`] owns the query; this module
//! only translates it to/from HTTP.

use std::time::{Duration, SystemTime};

use auth_gateway::{AuditService, SessionService};
use axum::extract::{Query, State};
use axum::routing::get;
use axum::{Json, Router};
use domain::{AuditEvent, AuditEventType, AuditFilter, AuditId};
use serde::{Deserialize, Serialize};

use crate::error::{ApiError, ErrorResponse};
use crate::rbac::require_action;
use crate::session::require_session;

/// Mount the audit routes, gated by [`require_session`] (any authenticated
/// session) *and* [`require_action`] the `admin:ViewAudit` action (ADR 0016;
/// `admin` has every capability). `GET` is exempt from CSRF (it is not a mutation),
/// so no CSRF header is required here.
///
/// Layer order matters: `require_action` is added first (so it becomes the inner
/// layer, running second) and `require_session` last (the outer layer,
/// running first) — `require_action` reads the `CurrentSession` only
/// `require_session` has populated by the time it runs.
pub fn routes(audit: AuditService, sessions: SessionService) -> Router {
    Router::new()
        .route("/audit/events", get(list_events))
        .with_state(audit)
        .layer(axum::middleware::from_fn_with_state(
            iam::catalog::VIEW_AUDIT,
            require_action,
        ))
        .layer(axum::middleware::from_fn_with_state(
            sessions,
            require_session,
        ))
}

/// `?limit=` and the filters (decision 0092), each optional; `limit` is
/// capped well below anything that could turn one request into an
/// unbounded table scan.
#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct ListQuery {
    /// Maximum number of events to return (default 50, capped at 200).
    limit: Option<u32>,
    /// Events at or after this instant, Unix epoch seconds.
    from: Option<u64>,
    /// Events before this instant, Unix epoch seconds.
    to: Option<u64>,
    /// One event type, or several separated by commas.
    event_type: Option<String>,
    /// A part of who did it, ignoring case: the account's display name or
    /// email, or the service account.
    actor: Option<String>,
    /// A part of the resource.
    resource: Option<String>,
    /// The id of the last event of the previous page: the answer starts
    /// after it.
    before: Option<String>,
}

impl ListQuery {
    /// The filter it asks for; 400 `event_type` for a type that is not one.
    fn filter(self) -> Result<AuditFilter, ApiError> {
        let at = |secs: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
        let event_types = self
            .event_type
            .as_deref()
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(AuditEventType::parse)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| ApiError::bad_request("event_type", e.to_string()))?;
        let text = |v: Option<String>| v.filter(|v| !v.trim().is_empty());
        Ok(AuditFilter {
            from: self.from.map(at),
            to: self.to.map(at),
            event_types,
            actor: text(self.actor),
            resource: text(self.resource),
            before: text(self.before).map(AuditId::new),
        })
    }
}

const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 200;

/// One audit event, as returned to the admin panel.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct EventOut {
    /// The event's opaque id.
    id: String,
    /// The event type (`login_succeeded`, `login_failed`, `locked_out`,
    /// `logged_out`, `password_reset_requested`, `password_reset_completed`,
    /// `oauth_linked`, `oauth_unlinked`, `user_created`, `activation_sent`,
    /// `user_deleted`, `user_updated`, `resource_created`, `resource_changed`,
    /// `secrets_changed`, `resource_deleted`, `run_started`, `draft_approved`, `credentials_issued`,
    /// `records_viewed`, `join_token_issued`, `join_token_used`,
    /// `join_token_refused`, `machine_approved`, `machine_draining`,
    /// `machine_retired`, `machine_sessions_ended`, `certificate_issued`,
    /// `certificate_refused`, `certificate_revoked`, `certificate_adopted`, `trino_held`, `trino_released`, `dolt_held`,
    /// `dolt_released`, `update_requested`, `silver_read`,
    /// `service_account_created`, `service_account_rotated`,
    /// `service_account_disabled`, `service_account_enabled`,
    /// `service_account_deleted`).
    event_type: String,
    /// The resolved admin id, when the event maps to a known account.
    admin_id: Option<String>,
    /// The email submitted, for login events (kept even when it matched no
    /// account).
    email_attempted: Option<String>,
    /// The client IP the request came from.
    ip: String,
    /// The client `User-Agent`, if any.
    user_agent: Option<String>,
    /// When the event happened, as Unix epoch seconds.
    occurred_at_epoch: u64,
    /// The IAM action it was done under, for an event on a module's resource.
    action: Option<String>,
    /// The resource it was done on (`source/core`).
    resource: Option<String>,
    /// The job, for credentials issued to one (the machine is in
    /// `service_account`), and for a view of values its view's job.
    job_id: Option<String>,
    /// The service account it came with, or the machine.
    service_account: Option<String>,
    /// Who did it: the account's display name, else its email, else the
    /// service account.
    actor: Option<String>,
    /// For a view of values, why it was revealed: a purpose's key
    /// (`quality_review`, `rule_writing`, `remediation`, `client_request`,
    /// `audit`, `other`, or one no longer offered). Absent before decision
    /// 0069 and for every other event.
    purpose: Option<String>,
    /// For a view of values, the ticket or case number it was revealed
    /// under, if given; for a read of silver, Trino's query id.
    reference: Option<String>,
    /// For a view of values, how many rows it showed; for a read of silver,
    /// how many rows the query answered.
    rows_shown: Option<u32>,
    /// For a view of values, the names of the columns or fields it showed,
    /// in order (a console column that is not a plain identifier by its
    /// position, `#2`); for a read of silver, the columns it read. Never a
    /// value.
    fields_shown: Option<Vec<String>>,
    /// For a read of silver through Trino, the SHA-256 of its statement,
    /// never the statement.
    statement_digest: Option<String>,
    /// The request it was written in, as its log lines and its answer's
    /// `X-Request-Id` name it (a module's event: the request the module
    /// served); absent outside a request.
    request_id: Option<String>,
}

impl From<AuditEvent> for EventOut {
    fn from(e: AuditEvent) -> Self {
        let (view, read) = (e.view, e.read);
        let (reference, rows_shown, fields_shown) = match (&view, &read) {
            (Some(v), _) => (
                v.reference.clone(),
                Some(v.rows_shown),
                Some(v.fields_shown.clone()),
            ),
            (None, Some(r)) => (
                r.query_id.clone(),
                Some(r.rows_shown),
                Some(r.fields_shown.clone()),
            ),
            (None, None) => (None, None, None),
        };
        Self {
            id: e.id.as_str().to_string(),
            event_type: e.event_type.as_str().to_string(),
            admin_id: e.admin_id.map(|id| id.as_str().to_string()),
            email_attempted: e.email_attempted,
            ip: e.ip,
            user_agent: e.user_agent,
            occurred_at_epoch: e
                .occurred_at
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            action: e.action,
            resource: e.resource,
            job_id: e.job_id,
            service_account: e.service_account,
            actor: e.actor,
            purpose: view.map(|v| v.purpose),
            reference,
            rows_shown,
            fields_shown,
            statement_digest: read.map(|r| r.statement_digest),
            request_id: e.request_id,
        }
    }
}

/// Handle `GET /audit/events`: the audit events the filters keep, newest
/// first, capped at [`MAX_LIMIT`] regardless of what the caller asks for.
#[utoipa::path(
    get,
    path = "/audit/events",
    params(ListQuery),
    responses(
        (status = 200, description = "Audit events, newest first", body = [EventOut]),
        (status = 400, description = "An event type that is not one", body = ErrorResponse),
        (status = 401, description = "No valid session", body = ErrorResponse),
        (status = 403, description = "Authenticated but not the admin role", body = ErrorResponse),
        (status = 500, description = "Internal error", body = ErrorResponse),
    ),
    tag = "audit",
)]
pub(crate) async fn list_events(
    State(audit): State<AuditService>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<EventOut>>, ApiError> {
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT).min(MAX_LIMIT);
    let filter = q.filter()?;
    let events = audit
        .list(&filter, limit)
        .await
        .map_err(|e| ApiError::internal(format!("audit: failed to list events: {e}")))?;
    Ok(Json(events.into_iter().map(EventOut::from).collect()))
}
