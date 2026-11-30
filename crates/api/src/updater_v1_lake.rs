//! `updater/v1`'s read of the main lake's values for a module of the
//! master (quality-sdk decision 0019, Open 1 ruled 2026-11-30), on the
//! internal entry point, for the update agent's certificate alone, as the
//! rest of [`crate::updater_v1`]:
//!
//! | Call                       | Does                                          |
//! | -------------------------- | --------------------------------------------- |
//! | `GET /updater/v1/lake`     | `{"values": {QD_LAKE_NAME, QD_LAKE_GATE, QD_LAKE_WAREHOUSE}}` |
//! | `GET /updater/v1/machines` | `{"machines": [{"names", "address"}]}`        |
//!
//! `values` is `null` until a machine of role `lake` is approved: the
//! agent's `module add` of a module that requires `lake` waits until then.
//! The same values a lake's consumers on joined machines get in the
//! registry answer; none is secret.
//!
//! `machines` is every live machine but the master whose address is known,
//! with its certificate's names (quality-sdk decision 0013, amendment of
//! 2026-11-30): the agent writes them as each master module's `hosts.yml`,
//! as `qd-node` does for a role's modules from the registry answer's
//! `machines`, since containers do not read the host's `/etc/hosts`.

use application::MachinesService;
use auth_gateway::http::client_cert::ClientCertificates;
use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::json;

use crate::machines::role_values::{lake_values, master_hosts, RoleSettings};
use crate::updater_v1::{require_updater, unavailable, Gate};

/// Mount the call.
pub fn routes(
    machines: MachinesService,
    certificates: ClientCertificates,
    settings: RoleSettings,
) -> Router {
    Router::new()
        .route("/updater/v1/lake", get(lake))
        .route("/updater/v1/machines", get(hosts))
        .with_state((machines.clone(), settings))
        .layer(axum::middleware::from_fn_with_state(
            Gate::new(machines, certificates),
            require_updater,
        ))
}

/// `GET /updater/v1/lake`.
async fn lake(State((machines, settings)): State<(MachinesService, RoleSettings)>) -> Response {
    match machines.list().await {
        Ok(all) => {
            let values = lake_values(&settings, &all);
            (
                [(header::CACHE_CONTROL, "no-store")],
                Json(json!({ "values": values })),
            )
                .into_response()
        }
        Err(e) => {
            tracing::warn!(error = ?e, "updater/v1 lake: the machines");
            unavailable()
        }
    }
}

/// `GET /updater/v1/machines`.
async fn hosts(State((machines, _)): State<(MachinesService, RoleSettings)>) -> Response {
    match machines.list().await {
        Ok(all) => (
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({ "machines": master_hosts(&all) })),
        )
            .into_response(),
        Err(e) => {
            tracing::warn!(error = ?e, "updater/v1 machines: the machines");
            unavailable()
        }
    }
}
