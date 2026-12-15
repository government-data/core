//! `GET /v1/machines` (quality-sdk decision 0011, the user's ruling 56):
//! the installation's live machines, for a module that must tell a machine
//! that is gone (the orchestrator: a cluster whose machine the core no
//! longer lists is gone), as `/v1/modules` lists the modules (0015). With
//! a module's machine client token for the core
//! ([`crate::platform_v1::require_module_client`]). A machine is live from
//! when it joins until it is retired; a retired one is not listed. Each
//! carries its certificate's names and its address (ruling 106): where it
//! last joined or renewed from, and for the master (`app`) the core's
//! `QD_CORE_ADDRESS`; `null` when not known.

use application::MachinesService;
use auth_gateway::{AuthorizationServer, Machine, MachineRole, MachineState};
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::json;

use crate::platform_v1::require_module_client;

/// Mount `GET /v1/machines`; `provider` is `None` without
/// `OIDC_SIGNING_KEY`, and then the call is a 503.
pub fn routes(provider: Option<AuthorizationServer>, machines: MachinesService) -> Router {
    Router::new()
        .route("/v1/machines", get(live))
        .with_state(machines)
        .layer(axum::middleware::from_fn_with_state(
            provider,
            require_module_client,
        ))
}

/// `{"machines": [{"name", "role", "state", "names", "address"}]}`: every
/// machine not retired, by name (its certificate's CN), its role, its
/// state (`pending`, `approved` or `draining`), its certificate's names
/// and its address.
async fn live(State(machines): State<MachinesService>) -> Response {
    match machines.list().await {
        Ok(list) => Json(json!({ "machines": live_machines(&list) })).into_response(),
        Err(e) => {
            tracing::error!("v1 machines: {e:?}");
            crate::updater_v1::unavailable()
        }
    }
}

/// The core's own address, from its `.env` (ruling 106).
pub(crate) fn core_address() -> Option<String> {
    let address = std::env::var("QD_CORE_ADDRESS").ok()?;
    let address = address.trim();
    address
        .parse::<std::net::IpAddr>()
        .is_ok()
        .then(|| address.to_string())
}

/// A machine's certificate names but the lake's stable ones.
fn own_names(m: &Machine) -> Vec<String> {
    let stable = [
        auth_gateway::LAKE_NAME.to_string(),
        format!(
            "{}{}",
            auth_gateway::LAKE_ADMIN_PREFIX,
            auth_gateway::LAKE_NAME
        ),
    ];
    m.role
        .certificate_names(&m.name)
        .into_iter()
        .filter(|n| !stable.contains(n))
        .collect()
}

/// Every machine not retired, as `GET /v1/machines` and the registry
/// answer list them, each with its own names: the lake's stable names
/// (`qd-lake`, core decision 0109), which every lake machine's certificate
/// carries, follow the lake, not a machine, and are not among them.
pub(crate) fn live_machines(list: &[Machine]) -> Vec<serde_json::Value> {
    let core = core_address();
    list.iter()
        .filter(|m| m.state != MachineState::Retired)
        .map(|m| {
            let address = match m.role {
                MachineRole::App => core.clone().or_else(|| m.address.clone()),
                _ => m.address.clone(),
            };
            json!({
                "name": m.name,
                "role": m.role.as_str(),
                "state": m.state.as_str(),
                "names": own_names(m),
                "address": address,
            })
        })
        .collect()
}
