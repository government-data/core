//! The HTTP boundary of the platform: who I am and the updates.
//!
//! Everything here is for people with a session (cookie, and CSRF on
//! mutations, through [`require_session`]). The capability each operation
//! needs is decided by [`PlatformService`] with the session's actor; here HTTP
//! is only translated.

use application::{PlatformError, PlatformService};
use auth_gateway::SessionService;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use iam::Actor;
use serde_json::{json, Value};

use crate::error::ApiError;
use crate::session::{require_session, CurrentSession};

mod updates;

use updates::*;

/// Mount the platform's routes.
pub fn routes(platform: PlatformService, sessions: SessionService) -> Router {
    Router::new()
        .route("/access/me", get(me))
        .route("/updates", get(get_updates))
        .route("/updates/policy", put(set_update_policy))
        .route("/updates/request", post(request_update))
        .with_state(platform)
        .layer(axum::middleware::from_fn_with_state(
            sessions,
            require_session,
        ))
}

pub(crate) fn to_api(e: PlatformError) -> ApiError {
    match e {
        PlatformError::NotFound => {
            ApiError::not_found(texts::tr!("api.platform.notFoundOrNoAccess"))
        }
        PlatformError::Forbidden => {
            ApiError::forbidden("forbidden", texts::tr!("api.platform.roleForbids"))
        }
        PlatformError::Invalid(m) => ApiError::bad_request("invalid", m),
        PlatformError::Conflict(m) => ApiError::conflict("conflict", m),
        PlatformError::Internal(m) => ApiError::internal(format!("platform: {m}")),
    }
}

type ApiResult<T> = Result<T, ApiError>;

/// The current session's actor, with its policies.
pub(crate) async fn actor(
    platform: &PlatformService,
    session: &CurrentSession,
) -> ApiResult<Actor> {
    platform
        .actor(
            &session.admin_id,
            &session.role,
            session.service_account.as_deref(),
        )
        .await
        .map_err(to_api)
}

/// Who I am and what I can do (so the UI shows its buttons).
async fn me(
    State(platform): State<PlatformService>,
    Extension(session): Extension<CurrentSession>,
) -> ApiResult<Json<Value>> {
    let actor = actor(&platform, &session).await?;
    // The core's actions and the installed modules' (decision 0107) it may
    // do on some resource (ADR 0016), for the UI: a module's own page asks
    // here, on the same site.
    let mut actions: Vec<String> = actor.actions().into_iter().map(str::to_string).collect();
    let modules = platform.module_actions().await.map_err(to_api)?;
    actions.extend(
        modules
            .into_iter()
            .filter(|a| a.module.installed && actor.can_some(&a.name))
            .map(|a| a.name),
    );
    // A person whose every action is a module's landing's (an owner of
    // records, quality decision 0112) starts on that page.
    let language = texts::current().code();
    let landing = platform
        .landing(actor.is_admin, &actions, language)
        .await
        .map(|(module, url)| json!({ "module": module, "url": url }));
    Ok(Json(json!({
        "admin_id": actor.admin_id,
        "is_admin": actor.is_admin,
        "service_account": actor.service_account,
        "actions": actions,
        "landing": landing,
        "version": domain::VERSION,
        // The platform's time zone (decision 0079), UTC when never set: the
        // default of a new schedule's form.
        "platform_timezone": platform.platform_timezone().await,
        // Maintenance (everyone) and new versions (administrators).
        "update_notice": platform.update_notice(&actor).await,
    })))
}
