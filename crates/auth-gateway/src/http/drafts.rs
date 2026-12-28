//! `/drafts/{key}`: the signed-in person's form drafts (see
//! [`crate::domain::drafts`]). A person's own only, by their browser session
//! (a service account's token is refused); no audit, DEBUG lines only.

use std::sync::Arc;
use std::time::SystemTime;

use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::put;
use axum::{Extension, Json, Router};
use serde::{Deserialize, Serialize};

use crate::domain::drafts::{DraftKey, DraftKeyError, DraftStore, DRAFT_MAX_BYTES, DRAFT_TTL};
use crate::domain::AdminId;
use crate::http::session::{require_session, CurrentSession};
use crate::SessionService;
use http_kit::error::ApiError;

/// Mount `GET|PUT|DELETE /drafts/{key}` behind the session.
pub fn routes(drafts: Arc<dyn DraftStore>, sessions: SessionService) -> Router {
    Router::new()
        .route(
            "/drafts/{key}",
            put(put_draft).get(get_draft).delete(delete_draft),
        )
        .with_state(drafts)
        // Bodies past the cap answer 413 from the handler (JSON); far past
        // it, from axum's limit.
        .layer(DefaultBodyLimit::max(DRAFT_MAX_BYTES * 4))
        .layer(axum::middleware::from_fn(browser_only))
        .layer(axum::middleware::from_fn_with_state(
            sessions,
            require_session,
        ))
}

/// A draft is a person's typing in their browser: a service account's token
/// has none.
async fn browser_only(request: Request, next: Next) -> Response {
    let by_token = request
        .extensions()
        .get::<CurrentSession>()
        .is_some_and(|c| c.service_account.is_some());
    if by_token {
        return ApiError::forbidden(
            "service_account_forbidden",
            "A service account's token has no drafts.",
        )
        .into_response();
    }
    next.run(request).await
}

/// The body of `PUT /drafts/{key}`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct DraftIn {
    /// The form's values, as the form keeps them (secrets left out by the
    /// client). At most 256 KiB with the rest of the body.
    #[schema(value_type = Object)]
    values: serde_json::Map<String, serde_json::Value>,
}

/// The body `GET /drafts/{key}` returns.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct DraftOut {
    /// The form's values as they were last saved.
    #[schema(value_type = Object)]
    values: serde_json::Value,
    /// When it was last saved (Unix seconds).
    updated_at: u64,
    /// When it goes if not saved again (Unix seconds).
    expires_at: u64,
}

fn key_of(raw: &str) -> Result<DraftKey, ApiError> {
    DraftKey::parse(raw).map_err(|e| {
        let why = match e {
            DraftKeyError::Length => "must be 1 to 200 characters",
            DraftKeyError::Character => "letters, digits and . _ - : ~ only",
        };
        let mut fields = std::collections::BTreeMap::new();
        fields.insert("key".to_string(), why.to_string());
        ApiError::validation(fields)
    })
}

fn unix(t: SystemTime) -> u64 {
    t.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn failed(what: &str, e: &crate::domain::RepositoryError) -> Response {
    tracing::warn!(error = %e, "draft {what} failed");
    ApiError::internal(format!("draft {what}")).into_response()
}

/// Handle `PUT /drafts/{key}`: keep the form's values for 24 hours.
#[utoipa::path(
    put,
    path = "/drafts/{key}",
    params(("key" = String, Path, description = "The form's key: route, form id and entity id")),
    request_body = DraftIn,
    responses(
        (status = 204, description = "Kept for 24 hours from now"),
        (status = 401, description = "No valid session"),
        (status = 403, description = "A service account's token, or the CSRF header is missing"),
        (status = 413, description = "Larger than 256 KiB"),
        (status = 422, description = "Not a valid key or body"),
    ),
    tag = "drafts",
)]
pub async fn put_draft(
    State(drafts): State<Arc<dyn DraftStore>>,
    Extension(current): Extension<CurrentSession>,
    Path(raw): Path<String>,
    body: axum::body::Bytes,
) -> Response {
    let key = match key_of(&raw) {
        Ok(k) => k,
        Err(e) => return e.into_response(),
    };
    if body.len() > DRAFT_MAX_BYTES {
        return ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "draft_too_large",
            "A draft holds at most 256 KiB.",
        )
        .into_response();
    }
    let Ok(parsed) = serde_json::from_slice::<DraftIn>(&body) else {
        let mut fields = std::collections::BTreeMap::new();
        fields.insert("values".to_string(), "must be a JSON object".to_string());
        return ApiError::validation(fields).into_response();
    };
    let account = AdminId::new(current.admin_id);
    let values = serde_json::Value::Object(parsed.values);
    match drafts.put(&account, &key, &values, DRAFT_TTL).await {
        Ok(()) => {
            tracing::debug!(key = key.as_str(), bytes = body.len(), "draft kept");
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => failed("save", &e),
    }
}

/// Handle `GET /drafts/{key}`: the person's live draft of that form.
#[utoipa::path(
    get,
    path = "/drafts/{key}",
    params(("key" = String, Path, description = "The form's key")),
    responses(
        (status = 200, description = "The draft", body = DraftOut),
        (status = 204, description = "No draft, or it expired (no body: a form without one is the usual case, not an error)"),
        (status = 401, description = "No valid session"),
        (status = 422, description = "Not a valid key"),
    ),
    tag = "drafts",
)]
pub async fn get_draft(
    State(drafts): State<Arc<dyn DraftStore>>,
    Extension(current): Extension<CurrentSession>,
    Path(raw): Path<String>,
) -> Response {
    let key = match key_of(&raw) {
        Ok(k) => k,
        Err(e) => return e.into_response(),
    };
    match drafts.get(&AdminId::new(current.admin_id), &key).await {
        Ok(Some(draft)) => {
            let mut response = Json(DraftOut {
                values: draft.body,
                updated_at: unix(draft.updated_at),
                expires_at: unix(draft.expires_at),
            })
            .into_response();
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        // None is the usual answer (most forms have no draft): 204, so the
        // browser logs no failed request on every form that keeps drafts.
        Ok(None) => {
            let mut response = StatusCode::NO_CONTENT.into_response();
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Err(e) => failed("read", &e),
    }
}

/// Handle `DELETE /drafts/{key}`: forget the person's draft of that form.
#[utoipa::path(
    delete,
    path = "/drafts/{key}",
    params(("key" = String, Path, description = "The form's key")),
    responses(
        (status = 204, description = "Gone (or there was none)"),
        (status = 401, description = "No valid session"),
        (status = 422, description = "Not a valid key"),
    ),
    tag = "drafts",
)]
pub async fn delete_draft(
    State(drafts): State<Arc<dyn DraftStore>>,
    Extension(current): Extension<CurrentSession>,
    Path(raw): Path<String>,
) -> Response {
    let key = match key_of(&raw) {
        Ok(k) => k,
        Err(e) => return e.into_response(),
    };
    match drafts.delete(&AdminId::new(current.admin_id), &key).await {
        Ok(()) => {
            tracing::debug!(key = key.as_str(), "draft forgotten");
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => failed("delete", &e),
    }
}

/// The sign-out hook that forgets the person's drafts.
#[derive(Clone)]
pub struct ForgetDraftsAtSignOut(pub Arc<dyn DraftStore>);

impl std::fmt::Debug for ForgetDraftsAtSignOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ForgetDraftsAtSignOut")
    }
}

#[async_trait::async_trait]
impl crate::SignOutHook for ForgetDraftsAtSignOut {
    async fn signed_out(&self, admin_id: &AdminId) {
        match self.0.delete_all(admin_id).await {
            Ok(n) => tracing::debug!(drafts = n, "drafts forgotten at sign-out"),
            Err(e) => tracing::warn!(error = %e, "drafts at sign-out"),
        }
    }
}
