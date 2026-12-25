//! `GET /notifications/stream`: the person's notifications live, as
//! server-sent events (decision 0113). One stream per open shell; each gets
//! the changes the process's one `LISTEN` hands to every stream (the
//! [`application::notifications::HubEvent`]s) and keeps what the person may
//! see now.
//!
//! Events: `notification` (id = its `seq`, data a notification without the
//! person's state, or with it when replayed), `refresh` (read the list
//! again: the person's read state changed elsewhere, or too much was
//! missed). A comment every [`KEEP_ALIVE`] keeps proxies from closing it
//! and checks the session: once it ended the stream ends (the browser's
//! reconnection is then refused 401). Opening it does not count as the
//! person's use of the session (it never slides the idle window).
//!
//! It starts after `?after=<seq>` (the list's `last_event_id`) or the
//! `Last-Event-ID` the browser sends on reconnecting, replaying what came
//! after; with neither, from now.

use std::convert::Infallible;
use std::time::Duration;

use application::notifications::{HubEvent, NotificationsService};
use auth_gateway::http::rbac::ActorResolver;
use auth_gateway::http::session::{CurrentSession, SESSION_COOKIE};
use auth_gateway::{SessionService, SessionToken};
use axum::extract::{Query, Request, State};
use axum::http::{HeaderMap, HeaderValue};
use axum::middleware::{from_fn_with_state, Next};
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Router};
use futures_util::stream::Stream;
use http_kit::error::ApiError;
use serde::Deserialize;
use tokio::sync::{broadcast, mpsc};

use crate::notifications::{actor_of, NotificationOut};

/// Between two comments on a quiet stream (Traefik closes an idle
/// connection after 90 s).
pub const KEEP_ALIVE: Duration = Duration::from_secs(25);

/// How long the browser waits before reconnecting (the event's `retry`).
const RETRY: Duration = Duration::from_secs(5);

/// Mount the stream behind its own session check.
pub fn routes(service: NotificationsService, sessions: SessionService) -> Router {
    Router::new()
        .route("/notifications/stream", get(stream))
        .with_state((service, sessions.clone()))
        .layer(from_fn_with_state(sessions, stream_session))
}

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find_map(|(k, v)| (k == name).then_some(v))
}

/// The browser's session, judged without using it (no idle window slid):
/// 401 without one. A service account's token has no stream.
async fn stream_session(
    State(sessions): State<SessionService>,
    mut request: Request,
    next: Next,
) -> Response {
    let Some(token) = cookie(request.headers(), SESSION_COOKIE).map(SessionToken::from_raw) else {
        return ApiError::unauthorized().into_response();
    };
    match sessions.identify(&token).await {
        Ok(who) => {
            request.extensions_mut().insert(CurrentSession {
                admin_id: who.admin_id.as_str().to_string(),
                role: who.role,
                token,
                service_account: None,
            });
            next.run(request).await
        }
        Err(_) => ApiError::unauthorized().into_response(),
    }
}

#[derive(Debug, Deserialize)]
pub struct After {
    after: Option<i64>,
}

/// What a stream needs.
struct Pump {
    service: NotificationsService,
    sessions: SessionService,
    session: CurrentSession,
    resolver: ActorResolver,
    tx: mpsc::Sender<Event>,
    /// The newest `seq` sent.
    last: i64,
}

/// Why a stream ends.
enum End {
    /// The browser went away.
    Gone,
    /// The session ended (or the person cannot be judged).
    Session,
}

/// Handle `GET /notifications/stream`.
#[utoipa::path(
    get,
    path = "/notifications/stream",
    params(("after" = Option<i64>, Query, description = "Replay what changed after this event id")),
    responses(
        (status = 200, description = "Server-sent events", content_type = "text/event-stream"),
        (status = 401, description = "No valid session"),
    ),
    tag = "notifications",
)]
pub async fn stream(
    State((service, sessions)): State<(NotificationsService, SessionService)>,
    Extension(session): Extension<CurrentSession>,
    Extension(resolver): Extension<ActorResolver>,
    Query(q): Query<After>,
    headers: HeaderMap,
) -> Response {
    let resumed = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<i64>().ok())
        .or(q.after);
    // Judged once up front: a person who may not be judged gets no stream.
    if let Err(r) = actor_of(&resolver, &session).await {
        return *r;
    }
    let (tx, rx) = mpsc::channel(64);
    let hub = service.subscribe();
    let last = match resumed {
        Some(seq) => seq,
        None => service.store().last_seq().await.unwrap_or(0),
    };
    let pump = Pump {
        service,
        sessions,
        session,
        resolver,
        tx,
        last,
    };
    tokio::spawn(pump.run(hub, resumed.is_some()));
    let mut response = Sse::new(events(rx)).into_response();
    let h = response.headers_mut();
    // No proxy may hold the events back.
    h.insert("x-accel-buffering", HeaderValue::from_static("no"));
    h.insert(
        axum::http::header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    response
}

fn events(rx: mpsc::Receiver<Event>) -> impl Stream<Item = Result<Event, Infallible>> {
    futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|event| (Ok(event), rx))
    })
}

impl Pump {
    async fn run(mut self, mut hub: broadcast::Receiver<HubEvent>, replay: bool) {
        let hello = Event::default().retry(RETRY).comment("open");
        if self.tx.send(hello).await.is_err() {
            return;
        }
        if replay && self.replay().await.is_err() {
            return;
        }
        let mut tick =
            tokio::time::interval_at(tokio::time::Instant::now() + KEEP_ALIVE, KEEP_ALIVE);
        let end = loop {
            let step = tokio::select! {
                () = self.tx.closed() => Err(End::Gone),
                event = hub.recv() => self.on(event).await,
                _ = tick.tick() => self.keep_alive().await,
            };
            if let Err(end) = step {
                break end;
            }
        };
        if matches!(end, End::Session) {
            tracing::debug!("a notifications stream ended with its session");
        }
    }

    async fn send(&self, event: Event) -> Result<(), End> {
        self.tx.send(event).await.map_err(|_| End::Gone)
    }

    async fn actor(&self) -> Result<iam::Actor, End> {
        actor_of(&self.resolver, &self.session)
            .await
            .map_err(|_| End::Session)
    }

    async fn on(
        &mut self,
        event: Result<HubEvent, broadcast::error::RecvError>,
    ) -> Result<(), End> {
        match event {
            Ok(HubEvent::Changed(n)) => {
                let actor = self.actor().await?;
                if !application::notifications::visible(&actor, &n.audience) {
                    return Ok(());
                }
                self.last = self.last.max(n.seq);
                self.send(notification(&NotificationOut::of(&n, None), self.last))
                    .await
            }
            Ok(HubEvent::Personal(account)) if account == self.session.admin_id => {
                self.send(refresh()).await
            }
            Ok(HubEvent::Personal(_)) => Ok(()),
            Ok(HubEvent::Resync) | Err(broadcast::error::RecvError::Lagged(_)) => {
                self.replay().await
            }
            Err(broadcast::error::RecvError::Closed) => Err(End::Gone),
        }
    }

    /// Send what changed after `last` that the person may see.
    async fn replay(&mut self) -> Result<(), End> {
        let actor = self.actor().await?;
        let (changes, last) = match self.service.replay_for(&actor, self.last).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(error = %e, "a notifications replay failed");
                return self.send(refresh()).await;
            }
        };
        self.last = self.last.max(last);
        let Some(changes) = changes else {
            return self.send(refresh()).await;
        };
        for (n, p) in &changes {
            self.send(notification(&NotificationOut::of(n, Some(p)), n.seq))
                .await?;
        }
        Ok(())
    }

    /// A comment, once the session is still there.
    async fn keep_alive(&self) -> Result<(), End> {
        if self.sessions.identify(&self.session.token).await.is_err() {
            return Err(End::Session);
        }
        self.send(Event::default().comment("keep-alive")).await
    }
}

fn notification(n: &NotificationOut, id: i64) -> Event {
    Event::default()
        .event("notification")
        .id(id.to_string())
        .json_data(n)
        .unwrap_or_else(|_| Event::default().comment("unserializable"))
}

fn refresh() -> Event {
    Event::default().event("refresh").data("{}")
}
