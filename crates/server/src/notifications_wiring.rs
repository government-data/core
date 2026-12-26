//! The notifications (decision 0113) on PostgreSQL: the use case, the one
//! listener per process that wakes the live streams, and the routes of
//! people (`/notifications…`) and modules (`/v1/notifications/{key}`).

use std::sync::Arc;

use application::notifications::NotificationsService;
use auth_gateway::{AuthorizationServer, SessionService};
use axum::Router;
use infrastructure::notifications_repo::CHANNEL;
use infrastructure::{PgNotifications, PgPool};

/// The use case, listening for every change from now on; a module writes
/// only while `updates` lists it installed.
pub(crate) fn service(pool: &PgPool, updates: application::UpdatesService) -> NotificationsService {
    let service = NotificationsService::new(Arc::new(PgNotifications::new(pool.clone())))
        .with_installed(Arc::new(updates));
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
    updates: application::UpdatesService,
) -> Router {
    api::notifications::routes(service.clone(), sessions).merge(api::notifications_v1::routes(
        provider,
        service,
        Some(updates),
    ))
}

/// The lake's long work in the bell (decision 0113, slice 3): a look every
/// [`application::LAKE_NOTICES_EVERY`], only changes written.
pub(crate) fn spawn_lake_notices(machines: application::MachinesService) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(application::LAKE_NOTICES_EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            machines.lake_notices_round().await;
        }
    });
}
