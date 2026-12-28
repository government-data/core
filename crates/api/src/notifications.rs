//! `/notifications`: the signed-in person's notifications (decision 0113),
//! what the shell's bell shows. Each person sees what their permissions
//! allow now (the audience judged at every read), without what they
//! dismissed; read and dismissed are theirs. A service account's token is
//! refused (the bell is a browser's). The live stream is
//! [`crate::notifications_stream`].
//!
//! | Call | Does |
//! | ---- | ---- |
//! | `GET /notifications` | `{items, unread, last_event_id}`: newest change first, at most 200 |
//! | `GET /notifications/stream?after=<seq>` | the live stream (SSE); `Last-Event-ID` on reconnecting |
//! | `POST /notifications/{id}/read` | read |
//! | `POST /notifications/read-all` | every one read |
//! | `POST /notifications/{id}/dismiss` | hidden for the person until its state changes |

use std::time::SystemTime;

use application::notifications::NotificationsService;
use auth_gateway::http::rbac::ActorResolver;
use auth_gateway::http::session::{require_session, CurrentSession};
use auth_gateway::SessionService;
use axum::extract::{Path, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{from_fn, from_fn_with_state, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use chrono::{DateTime, SecondsFormat, Utc};
use domain::notifications::{Notification, PersonalState, Texts};
use domain::AdminId;
use http_kit::error::ApiError;
use serde::Serialize;

/// Mount the person's routes (and the stream) behind the session.
pub fn routes(service: NotificationsService, sessions: SessionService) -> Router {
    let own = Router::new()
        .route("/notifications", get(list))
        .route("/notifications/read-all", post(read_all))
        .route("/notifications/{id}/read", post(read_one))
        .route("/notifications/{id}/dismiss", post(dismiss))
        .with_state(service.clone())
        .layer(from_fn(browser_only))
        .layer(from_fn_with_state(sessions.clone(), require_session));
    own.merge(crate::notifications_stream::routes(service, sessions))
}

/// The bell is a person's in their browser: a service account's token has
/// none.
pub(crate) async fn browser_only(request: Request, next: Next) -> Response {
    let by_token = request
        .extensions()
        .get::<CurrentSession>()
        .is_some_and(|c| c.service_account.is_some());
    if by_token {
        return ApiError::forbidden(
            "service_account_forbidden",
            "A service account's token has no notifications.",
        )
        .into_response();
    }
    next.run(request).await
}

/// A text in both languages.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct TextsOut {
    es: String,
    en: String,
}

impl From<&Texts> for TextsOut {
    fn from(t: &Texts) -> Self {
        Self {
            es: t.es.clone(),
            en: t.en.clone(),
        }
    }
}

/// How far an operation is.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ProgressOut {
    /// The stage it is in.
    stage: Option<TextsOut>,
    /// `step` of `steps`, when it counts them.
    step: Option<u32>,
    steps: Option<u32>,
}

/// One fact the bell lists under a notification: a label in both
/// languages and a plain-text value.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct FactOut {
    label: TextsOut,
    /// Plain text (never markup); a moment (`YYYY-MM-DDTHH:MM:SSZ`) or a
    /// path of the shell when `kind` says so.
    value: String,
    /// `time` or `link`; absent for a plain text.
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<&'static str>,
}

/// What the person did with it. Absent from a live event (the browser keeps
/// what it knew).
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PersonalOut {
    read_at: Option<String>,
    dismissed_at: Option<String>,
}

/// A notification as the browser gets it.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct NotificationOut {
    id: String,
    /// The producer's key (`core:update:1.4.2`).
    key: String,
    /// `core` or the module's name.
    producer: String,
    /// running, done, failed or notice
    state: &'static str,
    title: TextsOut,
    detail: Option<TextsOut>,
    progress: Option<ProgressOut>,
    /// A path of the shell.
    link: Option<String>,
    /// What the bell lists when it is opened (at most 12; empty: none).
    facts: Vec<FactOut>,
    created_at: String,
    updated_at: String,
    /// When its state last changed: a read or dismissal before it no
    /// longer counts.
    state_changed_at: String,
    /// Its last change (the stream's event id).
    seq: i64,
    /// Removed by its producer (the stream tells; the list never has one).
    removed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    personal: Option<PersonalOut>,
}

fn when(t: SystemTime) -> String {
    DateTime::<Utc>::from(t).to_rfc3339_opts(SecondsFormat::Millis, true)
}

impl NotificationOut {
    /// The notification, with the person's state when it is known.
    #[must_use]
    pub fn of(n: &Notification, personal: Option<&PersonalState>) -> Self {
        Self {
            id: n.id.clone(),
            key: n.key.clone(),
            producer: n.producer.clone(),
            state: n.state.as_str(),
            title: (&n.title).into(),
            detail: n.detail.as_ref().map(Into::into),
            progress: n.progress.as_ref().map(|p| ProgressOut {
                stage: p.stage.as_ref().map(Into::into),
                step: p.step,
                steps: p.steps,
            }),
            link: n.link.clone(),
            facts: n
                .facts
                .iter()
                .map(|f| FactOut {
                    label: (&f.label).into(),
                    value: f.value.clone(),
                    kind: (f.kind != domain::notifications::FactKind::Text)
                        .then(|| f.kind.as_str()),
                })
                .collect(),
            created_at: when(n.created_at),
            updated_at: when(n.updated_at),
            state_changed_at: when(n.state_changed_at),
            seq: n.seq,
            removed: n.removed,
            personal: personal.map(|p| PersonalOut {
                read_at: p.read_at.map(when),
                dismissed_at: p.dismissed_at.map(when),
            }),
        }
    }
}

/// `GET /notifications`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct NotificationsOut {
    items: Vec<NotificationOut>,
    /// How many of them the person has not read (since their last change).
    unread: usize,
    /// Open the stream with `?after=` this, so nothing is missed between.
    last_event_id: i64,
}

/// The session's actor (who it is and what it may do now).
pub(crate) async fn actor_of(
    resolver: &ActorResolver,
    session: &CurrentSession,
) -> Result<iam::Actor, Box<Response>> {
    resolver.0.actor(session).await.map_err(|error| {
        tracing::warn!(%error, "could not build the session's actor");
        Box::new(
            ApiError::forbidden("forbidden", "You do not have permission to do that.")
                .into_response(),
        )
    })
}

fn failed(what: &str, e: &domain::RepositoryError) -> Response {
    tracing::warn!(error = %e, "notifications {what} failed");
    ApiError::internal(format!("notifications {what}")).into_response()
}

/// Handle `GET /notifications`: what the person sees now.
#[utoipa::path(
    get,
    path = "/notifications",
    responses(
        (status = 200, description = "The person's notifications", body = NotificationsOut),
        (status = 401, description = "No valid session"),
        (status = 403, description = "A service account's token"),
    ),
    tag = "notifications",
)]
pub async fn list(
    State(service): State<NotificationsService>,
    Extension(session): Extension<CurrentSession>,
    Extension(resolver): Extension<ActorResolver>,
) -> Response {
    let actor = match actor_of(&resolver, &session).await {
        Ok(a) => a,
        Err(r) => return *r,
    };
    match service.list_for(&actor).await {
        Ok(list) => {
            let body = NotificationsOut {
                items: list
                    .items
                    .iter()
                    .map(|(n, p)| NotificationOut::of(n, Some(p)))
                    .collect(),
                unread: list.unread,
                last_event_id: list.last_seq,
            };
            let mut response = Json(body).into_response();
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Err(e) => failed("list", &e),
    }
}

/// Handle `POST /notifications/{id}/read`.
#[utoipa::path(
    post,
    path = "/notifications/{id}/read",
    params(("id" = String, Path, description = "The notification's id")),
    responses(
        (status = 204, description = "Read (nothing when there is no such one)"),
        (status = 401, description = "No valid session"),
        (status = 403, description = "A service account's token, or no CSRF header"),
    ),
    tag = "notifications",
)]
pub async fn read_one(
    State(service): State<NotificationsService>,
    Extension(session): Extension<CurrentSession>,
    Path(id): Path<String>,
) -> Response {
    let account = AdminId::new(session.admin_id);
    match service.mark_read(&account, Some(&[id])).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => failed("read", &e),
    }
}

/// Handle `POST /notifications/read-all`.
#[utoipa::path(
    post,
    path = "/notifications/read-all",
    responses(
        (status = 204, description = "Every one read"),
        (status = 401, description = "No valid session"),
        (status = 403, description = "A service account's token, or no CSRF header"),
    ),
    tag = "notifications",
)]
pub async fn read_all(
    State(service): State<NotificationsService>,
    Extension(session): Extension<CurrentSession>,
) -> Response {
    let account = AdminId::new(session.admin_id);
    match service.mark_read(&account, None).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => failed("read", &e),
    }
}

/// Handle `POST /notifications/{id}/dismiss`.
#[utoipa::path(
    post,
    path = "/notifications/{id}/dismiss",
    params(("id" = String, Path, description = "The notification's id")),
    responses(
        (status = 204, description = "Hidden for the person until its state changes"),
        (status = 401, description = "No valid session"),
        (status = 403, description = "A service account's token, or no CSRF header"),
    ),
    tag = "notifications",
)]
pub async fn dismiss(
    State(service): State<NotificationsService>,
    Extension(session): Extension<CurrentSession>,
    Path(id): Path<String>,
) -> Response {
    let account = AdminId::new(session.admin_id);
    match service.dismiss(&account, &id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => failed("dismiss", &e),
    }
}
