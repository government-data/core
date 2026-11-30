//! `GET /machines/join-roles`: the machine roles Settings → Execution
//! offers to join (ruling R3 of 2026-11-29): those the installed modules'
//! `topology` declares that the core can issue a token for, never the
//! master's own (`app`, `updater`). With `admin:ManageMachines`, as issuing
//! the token.

use application::UpdatesService;
use auth_gateway::MachineRole;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use utoipa::ToSchema;

use auth_gateway::SessionService;

use crate::rbac::require_action;
use crate::session::require_session;

/// Mount the route behind a session that may manage machines.
pub fn routes(updates: UpdatesService, sessions: SessionService) -> Router {
    Router::new()
        .route("/machines/join-roles", get(join_roles_handler))
        .with_state(updates)
        .layer(axum::middleware::from_fn_with_state(
            iam::catalog::MANAGE_MACHINES,
            require_action,
        ))
        .layer(axum::middleware::from_fn_with_state(
            sessions,
            require_session,
        ))
}

/// The roles a machine may join with, by name.
#[derive(Debug, Serialize, ToSchema)]
pub struct JoinRolesOut {
    roles: Vec<String>,
}

/// `GET /machines/join-roles`.
#[utoipa::path(
    get,
    path = "/machines/join-roles",
    responses(
        (status = 200, description = "The roles the installed modules declare", body = JoinRolesOut),
        (status = 401, description = "No valid session"),
        (status = 403, description = "Without admin:ManageMachines"),
        (status = 503, description = "The installed modules could not be read"),
    ),
    tag = "machines",
)]
pub async fn join_roles_handler(State(updates): State<UpdatesService>) -> Response {
    match updates.declared_roles().await {
        Ok(roles) => Json(JoinRolesOut {
            roles: joinable(roles),
        })
        .into_response(),
        Err(e) => {
            tracing::error!("join roles: the installed modules: {e}");
            crate::updater_v1::unavailable()
        }
    }
}

/// The roles a token can be issued for.
fn joinable(roles: Vec<String>) -> Vec<String> {
    roles
        .into_iter()
        .filter(|r| MachineRole::parse(r).is_some_and(MachineRole::joins))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::joinable;

    #[test]
    fn only_roles_a_token_can_be_issued_for_are_offered() {
        let declared = [
            "app",
            "lake",
            "lake-replica",
            "made-up",
            "trino-worker",
            "updater",
        ];
        let declared = declared.iter().map(|r| (*r).to_string()).collect();
        assert_eq!(joinable(declared), ["lake", "lake-replica", "trino-worker"]);
    }
}
