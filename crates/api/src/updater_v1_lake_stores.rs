//! `updater/v1`'s call for a module's stores in the lake (quality-sdk
//! decision 0019 point 4), on the internal entry point, for the update
//! agent's certificate alone, as the rest of [`crate::updater_v1`]:
//!
//! | Call                                           | Does                               |
//! | ---------------------------------------------- | ---------------------------------- |
//! | `PUT /updater/v1/modules/{module}/lake-stores` | makes its stores and their users   |
//!
//! The body is `{"stores": {"<name>": {"access_key", "secret_key"}}}`, the
//! keys the module's agent issued; the answer is `200 {"stores": [{name,
//! bucket, state: made|present|failed, detail?}]}`, one per store, so a
//! store the lake could not make (an adapter that serves no stores
//! answers `unknown`) is reported and the others still made. Sending the
//! same keys again changes nothing. The body is read here so that no
//! refusal quotes it; no key is logged or audited.

use std::collections::BTreeMap;

use application::lake::LakeKeys;
use application::{MachinesService, StoreState};
use auth_gateway::http::client_cert::ClientCertificates;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::put;
use axum::{Extension, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::ClientIp;
use crate::updater_v1::{refusal, require_updater, unavailable, Caller, Gate};

/// The largest body taken: four stores' keys, with room.
const BODY_LIMIT: usize = 16 * 1024;

/// Mount the call.
pub fn routes(machines: MachinesService, certificates: ClientCertificates) -> Router {
    Router::new()
        .route(
            "/updater/v1/modules/{module}/lake-stores",
            put(lake_stores).layer(axum::extract::DefaultBodyLimit::max(BODY_LIMIT)),
        )
        .with_state(machines.clone())
        .layer(axum::middleware::from_fn_with_state(
            Gate::new(machines, certificates),
            require_updater,
        ))
}

#[derive(Deserialize)]
struct Keys {
    access_key: String,
    secret_key: String,
}

#[derive(Deserialize)]
struct Body {
    stores: BTreeMap<String, Keys>,
}

/// `PUT /updater/v1/modules/{module}/lake-stores`.
async fn lake_stores(
    State(machines): State<MachinesService>,
    Extension(caller): Extension<Caller>,
    Path(module): Path<String>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Ok(body) = serde_json::from_slice::<Body>(&body) else {
        return refusal(StatusCode::BAD_REQUEST, "not a list of stores and keys");
    };
    let stores: Vec<(String, LakeKeys)> = body
        .stores
        .into_iter()
        .map(|(name, k)| {
            let keys = LakeKeys {
                access_key: k.access_key.trim().to_string(),
                secret_key: k.secret_key.trim().to_string(),
            };
            (name, keys)
        })
        .collect();
    if stores
        .iter()
        .any(|(_, k)| k.access_key.is_empty() || k.secret_key.is_empty())
    {
        return refusal(StatusCode::BAD_REQUEST, "a store's keys are empty");
    }
    let origin = crate::machines::origin(ip, &headers);
    let made = machines
        .ensure_lake_stores(&module, &stores, &caller.machine, &origin)
        .await;
    match made {
        Ok(outcomes) => {
            let stores: Vec<Value> = outcomes
                .into_iter()
                .map(|o| {
                    let (state, detail) = match o.state {
                        StoreState::Made => ("made", None),
                        StoreState::Present => ("present", None),
                        StoreState::Failed(why) => ("failed", Some(why)),
                    };
                    let mut store = json!({ "name": o.name, "bucket": o.bucket, "state": state });
                    if let Some(detail) = detail {
                        store["detail"] = json!(detail);
                    }
                    store
                })
                .collect();
            Json(json!({ "stores": stores })).into_response()
        }
        Err(application::lake::LakeError::Invalid(why)) => refusal(StatusCode::BAD_REQUEST, why),
        Err(e) => {
            tracing::warn!(%module, error = %e, "updater/v1 lake-stores");
            unavailable()
        }
    }
}
