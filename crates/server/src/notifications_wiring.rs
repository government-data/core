//! The notifications (decision 0113) on PostgreSQL: the use case, the one
//! listener per process that wakes the live streams, and the routes of
//! people (`/notifications…`) and modules (`/v1/notifications/{key}`).

use std::sync::Arc;

use application::notifications::NotificationsService;
use auth_gateway::{AuthorizationServer, SessionService};
use axum::Router;
use infrastructure::notifications_repo::CHANNEL;
use infrastructure::{PgNotifications, PgPool};

/// The use case, listening for every change from now on.
pub(crate) fn service(pool: &PgPool) -> NotificationsService {
    let service = NotificationsService::new(Arc::new(PgNotifications::new(pool.clone())));
    let woken = service.clone();
    infrastructure::permission_notices::spawn_channel_listener(pool.clone(), CHANNEL, move |p| {
        woken.notified(p);
    });
    service
}

/// The routes of people and modules.
pub(crate) fn routes(
    service: NotificationsService,
    sessions: SessionService,
    provider: Option<AuthorizationServer>,
) -> Router {
    api::notifications::routes(service.clone(), sessions)
        .merge(api::notifications_v1::routes(provider, service))
}
