//! Service accounts (ADR 0016; quality decision 0114, point 4): tokens for
//! integrations, scripts and an entity's ETL, which call the core's API or a
//! module's routes with `Authorization: Bearer <access key>.<secret>`.
//!
//! | Route                                     | Does                                       |
//! | ----------------------------------------- | ------------------------------------------ |
//! | `GET /iam/service-accounts`               | one's own (or all, `admin:ManagePolicies`) |
//! | `POST /iam/service-accounts`              | make one; its token answered once          |
//! | `POST /iam/service-accounts/{id}/rotate`  | a new token answered once; the old refused |
//! | `POST /iam/service-accounts/{id}/disable` | its token refused, kept with its policies  |
//! | `POST /iam/service-accounts/{id}/enable`  | its token taken again                      |
//! | `DELETE /iam/service-accounts/{id}`       | remove it; its token refused               |
//!
//! Behind [`crate::session::require_session`] (the routes' parent): a
//! person's session with CSRF, or a token, which may list but not change
//! service accounts. Each change is audited (`service_account_*`, who, the
//! request id); neither the token nor its hash is logged or recorded.

use std::time::SystemTime;

use application::{CreatedServiceAccount, PlatformService};
use auth_gateway::AuditService;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use chrono::{DateTime, Utc};
use domain::{AdminId, AuditEventType, NewActionAudit};
use iam::Actor;
use platform::ServiceAccount;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::ClientIp;
use crate::error::ApiError;
use crate::platform::{actor, to_api};
use crate::session::CurrentSession;

type ApiResult<T> = Result<T, ApiError>;

/// What the routes hold.
#[derive(Clone)]
struct Accounts {
    platform: PlatformService,
    audit: AuditService,
}

/// The service accounts' routes, to merge under the session middleware.
pub fn service_account_routes(platform: PlatformService, audit: AuditService) -> Router {
    Router::new()
        .route("/iam/service-accounts", get(list).post(create))
        .route("/iam/service-accounts/{id}", axum::routing::delete(delete))
        .route("/iam/service-accounts/{id}/rotate", post(rotate))
        .route("/iam/service-accounts/{id}/disable", post(disable))
        .route("/iam/service-accounts/{id}/enable", post(enable))
        .with_state(Accounts { platform, audit })
}

/// Where a request came from, for its audit row.
struct Origin {
    ip: String,
    user_agent: Option<String>,
}

impl Origin {
    fn of(ip: String, headers: &HeaderMap) -> Self {
        let user_agent = headers
            .get(header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.chars().take(512).collect());
        Self { ip, user_agent }
    }
}

/// What the audit names a service account by.
struct Named<'a> {
    id: &'a str,
    owner: &'a str,
    name: &'a str,
    access_key: &'a str,
}

impl<'a> From<&'a ServiceAccount> for Named<'a> {
    fn from(sa: &'a ServiceAccount) -> Self {
        Self {
            id: &sa.id,
            owner: &sa.owner_email,
            name: &sa.name,
            access_key: &sa.access_key,
        }
    }
}

/// Record a change; a failure is logged, the change stays (as every other
/// audit write of the API).
async fn audited(
    audit: &AuditService,
    event_type: AuditEventType,
    by: &Actor,
    sa: Named<'_>,
    origin: &Origin,
) {
    let event = NewActionAudit {
        event_type,
        admin_id: Some(AdminId::new(by.admin_id.clone())),
        service_account: Some(sa.id.to_string()),
        job_id: None,
        action: sa.access_key.to_string(),
        resource: format!("service-account/{}/{}", sa.owner, sa.name),
        ip: origin.ip.clone(),
        user_agent: origin.user_agent.clone(),
        occurred_at: SystemTime::now(),
    };
    if let Err(e) = audit.record_action(&event).await {
        tracing::warn!(
            event = event_type.as_str(),
            "service accounts: audit not recorded: {e}"
        );
    }
}

async fn list(
    State(s): State<Accounts>,
    Extension(session): Extension<CurrentSession>,
) -> ApiResult<Json<Value>> {
    let actor = actor(&s.platform, &session).await?;
    let list = s
        .platform
        .list_service_accounts(&actor)
        .await
        .map_err(to_api)?;
    Ok(Json(json!(list)))
}

#[derive(Debug, Deserialize)]
struct CreateBody {
    name: String,
    #[serde(default)]
    policies: Vec<String>,
    expires_at: Option<DateTime<Utc>>,
}

/// The answer that carries a token: never cached.
fn once(created: &CreatedServiceAccount) -> ([(header::HeaderName, &'static str); 1], Json<Value>) {
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "id": created.id,
            "name": created.name,
            "access_key": created.access_key,
            "token": created.token,
        })),
    )
}

/// Make a service account for oneself: the answer carries its token, which
/// is never shown again.
async fn create(
    State(s): State<Accounts>,
    Extension(session): Extension<CurrentSession>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(body): Json<CreateBody>,
) -> ApiResult<(StatusCode, impl axum::response::IntoResponse)> {
    let actor = actor(&s.platform, &session).await?;
    let created = s
        .platform
        .create_service_account(&actor, &body.name, &body.policies, body.expires_at)
        .await
        .map_err(to_api)?;
    let owner = s
        .platform
        .service_account_for(&actor, &created.id)
        .await
        .map(|sa| sa.owner_email)
        .unwrap_or_default();
    let named = Named {
        id: &created.id,
        owner: &owner,
        name: &created.name,
        access_key: &created.access_key,
    };
    let origin = Origin::of(ip, &headers);
    audited(
        &s.audit,
        AuditEventType::ServiceAccountCreated,
        &actor,
        named,
        &origin,
    )
    .await;
    Ok((StatusCode::CREATED, once(&created)))
}

/// A new token: the answer carries it, once; the old one is refused at once.
async fn rotate(
    State(s): State<Accounts>,
    Extension(session): Extension<CurrentSession>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<impl axum::response::IntoResponse> {
    let actor = actor(&s.platform, &session).await?;
    let before = s
        .platform
        .service_account_for(&actor, &id)
        .await
        .map_err(to_api)?;
    let rotated = s
        .platform
        .rotate_service_account(&actor, &id)
        .await
        .map_err(to_api)?;
    let named = Named {
        access_key: &rotated.access_key,
        ..Named::from(&before)
    };
    let origin = Origin::of(ip, &headers);
    audited(
        &s.audit,
        AuditEventType::ServiceAccountRotated,
        &actor,
        named,
        &origin,
    )
    .await;
    Ok(once(&rotated))
}

async fn disable(
    state: State<Accounts>,
    session: Extension<CurrentSession>,
    ip: ClientIp,
    headers: HeaderMap,
    id: Path<String>,
) -> ApiResult<StatusCode> {
    set_disabled(state, session, ip, headers, id, true).await
}

async fn enable(
    state: State<Accounts>,
    session: Extension<CurrentSession>,
    ip: ClientIp,
    headers: HeaderMap,
    id: Path<String>,
) -> ApiResult<StatusCode> {
    set_disabled(state, session, ip, headers, id, false).await
}

async fn set_disabled(
    State(s): State<Accounts>,
    Extension(session): Extension<CurrentSession>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Path(id): Path<String>,
    disabled: bool,
) -> ApiResult<StatusCode> {
    let actor = actor(&s.platform, &session).await?;
    let sa = s
        .platform
        .set_service_account_disabled(&actor, &id, disabled)
        .await
        .map_err(to_api)?;
    // Only a change is a change: disabling one already disabled records
    // nothing.
    if sa.disabled_at.is_some() != disabled {
        let event = if disabled {
            AuditEventType::ServiceAccountDisabled
        } else {
            AuditEventType::ServiceAccountEnabled
        };
        let origin = Origin::of(ip, &headers);
        audited(&s.audit, event, &actor, Named::from(&sa), &origin).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn delete(
    State(s): State<Accounts>,
    Extension(session): Extension<CurrentSession>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let actor = actor(&s.platform, &session).await?;
    let sa = s
        .platform
        .delete_service_account(&actor, &id)
        .await
        .map_err(to_api)?;
    let origin = Origin::of(ip, &headers);
    audited(
        &s.audit,
        AuditEventType::ServiceAccountDeleted,
        &actor,
        Named::from(&sa),
        &origin,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}
