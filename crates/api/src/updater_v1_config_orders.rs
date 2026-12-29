//! `updater/v1`'s configuration orders (decision 0114): what a person asked
//! in Settings → Entity configuration ([`crate::config_orders`]), taken by
//! the update agent at its round, behind the agent's certificate.
//!
//! | Call | Does |
//! | --- | --- |
//! | `GET /updater/v1/config-orders/next` | `{order}`: the oldest queued order, handed once (its archive or passwords dropped here then), or `null` |
//! | `PUT /updater/v1/config-orders/{id}` | what it ended in: `{ok, version?, detail?, lines}` |
//!
//! Neither body is logged.

use application::{ConfigOrderOutcome, UpdatesError, UpdatesService};
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;

/// `GET /updater/v1/config-orders/next`.
pub(crate) async fn next(State(updates): State<UpdatesService>) -> Response {
    let order = updates.take_config_order(chrono::Utc::now());
    if let Some(o) = &order {
        tracing::info!(id = %o["id"].as_str().unwrap_or_default(),
                       kind = %o["kind"].as_str().unwrap_or_default(),
                       "configuration order handed to the agent");
    }
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "order": order })),
    )
        .into_response()
}

#[derive(Deserialize)]
pub(crate) struct Done {
    ok: bool,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    detail: String,
    #[serde(default)]
    lines: Vec<String>,
}

/// `PUT /updater/v1/config-orders/{id}`.
pub(crate) async fn done(
    State(updates): State<UpdatesService>,
    Path(id): Path<String>,
    Json(body): Json<Done>,
) -> Response {
    let outcome = ConfigOrderOutcome {
        ok: body.ok,
        version: body.version,
        detail: body.detail,
        lines: body.lines,
    };
    match updates.config_order_done(&id, outcome, chrono::Utc::now()) {
        Ok(v) => {
            tracing::info!(id = %v.id, state = v.state.name(), "configuration order ended");
            StatusCode::NO_CONTENT.into_response()
        }
        Err(UpdatesError::Invalid(_, why)) => {
            (StatusCode::NOT_FOUND, Json(json!({ "error": why }))).into_response()
        }
        Err(UpdatesError::Conflict(why)) => {
            (StatusCode::CONFLICT, Json(json!({ "error": why }))).into_response()
        }
        Err(UpdatesError::Unavailable(why)) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": why })),
        )
            .into_response(),
    }
}
