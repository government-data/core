//! What a joined machine runs of its role (gap 5 of the update tests,
//! 2026-12-09), with the machine's certificate on Traefik's internal entry
//! point, as it asks for the registry:
//!
//! - `GET /internal/machines/role-state`: `{"revision": "<hex>" | null,
//!   "machines": [{"names", "address"}]}`, the revision its role should run
//!   ([`application::UpdatesService::role_revision`]), `null` when no
//!   installed module declares its role, and the other live machines as the
//!   registry hands them (its `hosts.yml`). The node agent asks every
//!   minute and takes the role again (the registry's round) when either is
//!   not the one it runs: a machine joined or retired reaches every other
//!   one's names within a minute, as a release does (a Trino worker joined
//!   after another is otherwise unknown to it, and their exchanges fail).
//!   The machines are not in the revision: the update agent's rollout reads
//!   the revision alone. Cheap: no token, no audit.
//! - `PUT /internal/machines/role-state`: its report, `{"revision": "…",
//!   "modules": [{"name", "state": "healthy" | "starting" | "unhealthy",
//!   "detail"?, "logs"?}]}`, after it brings its services up and every
//!   minute; `204`. Container states, and for a module not healthy its
//!   failing containers' last lines (bounded and masked by the machine,
//!   kept to 4 KB here), which the update's outcome quotes.

use application::{MachinesService, ModuleRun, RoleReport, UpdatesService};
use auth_gateway::http::client_cert::ClientCertificateError;
use auth_gateway::MachineCertificate;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use super::role_backups::approved;
use crate::auth::ClientIp;

/// The path, as the API sees it (Traefik strips `/api`).
pub const ROLE_STATE_PATH: &str = "/internal/machines/role-state";

/// The largest report taken.
const BODY_LIMIT: usize = 64 * 1024;
/// The most modules a report names.
const MAX_MODULES: usize = 64;

/// Mount the route; the certificates' trust is the registry's extension.
pub fn routes(machines: MachinesService, updates: UpdatesService) -> Router {
    Router::new()
        .route(
            ROLE_STATE_PATH,
            get(revision_handler)
                .put(report_handler)
                .layer(axum::extract::DefaultBodyLimit::max(BODY_LIMIT)),
        )
        .with_state((machines, updates))
}

#[derive(Deserialize)]
struct Module {
    name: String,
    state: String,
    #[serde(default)]
    detail: Option<String>,
    /// Its failing containers' last lines (unhealthy only).
    #[serde(default)]
    logs: Option<String>,
}

#[derive(Deserialize)]
struct Report {
    revision: String,
    #[serde(default)]
    modules: Vec<Module>,
}

async fn revision_handler(
    State((machines, updates)): State<(MachinesService, UpdatesService)>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    presented: Result<MachineCertificate, ClientCertificateError>,
) -> Response {
    let machine = match approved(&machines, presented, ip, &headers).await {
        Ok(machine) => machine,
        Err(refused) => return *refused,
    };
    updates.machine_asked(&machine.name);
    let unavailable = || {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "try again later" })),
        )
            .into_response()
    };
    let all = match machines.list().await {
        Ok(all) => all,
        Err(e) => {
            tracing::error!("role-state: the machines: {e:?}");
            return unavailable();
        }
    };
    let hosts = super::role_values::hosts(&machine, &all);
    // A lake machine's revision covers the lake's pools (as the registry's
    // answer does), so a pool formed reaches every node within a minute.
    let mut pools = std::collections::BTreeMap::new();
    if machine.role == auth_gateway::MachineRole::Lake {
        match machines.lake_layout(&all).await {
            Ok(layout) => pools = MachinesService::lake_pool_values(&machine, &layout),
            Err(e) => {
                tracing::error!("role-state: the lake's pools: {e:?}");
                return unavailable();
            }
        }
    }
    match updates.role_revision(machine.role.as_str()).await {
        Ok(revision) => {
            let revision =
                revision.map(|r| application::machine_revision(&r, &pools));
            Json(json!({ "revision": revision, "machines": hosts })).into_response()
        }
        Err(e) => {
            tracing::error!("role-state: the installed modules: {e}");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": "try again later" })),
            )
                .into_response()
        }
    }
}

async fn report_handler(
    State((machines, updates)): State<(MachinesService, UpdatesService)>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    presented: Result<MachineCertificate, ClientCertificateError>,
    body: Bytes,
) -> Response {
    let machine = match approved(&machines, presented, ip, &headers).await {
        Ok(machine) => machine,
        Err(refused) => return *refused,
    };
    let bad = |why: &str| (StatusCode::BAD_REQUEST, Json(json!({ "error": why }))).into_response();
    let Ok(report) = serde_json::from_slice::<Report>(&body) else {
        return bad("not a revision and a list of modules");
    };
    let hex = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
    let states = ["healthy", "starting", "unhealthy"];
    if !hex(&report.revision)
        || report.modules.len() > MAX_MODULES
        || report
            .modules
            .iter()
            .any(|m| m.name.is_empty() || m.name.len() > 64 || !states.contains(&m.state.as_str()))
    {
        return bad("a revision of 64 hex digits and modules each healthy, starting or unhealthy");
    }
    updates.report_role_state(
        &machine.name,
        RoleReport {
            revision: report.revision.to_ascii_lowercase(),
            modules: report
                .modules
                .into_iter()
                .map(|m| ModuleRun {
                    name: m.name,
                    logs: m.logs.filter(|_| m.state == "unhealthy"),
                    state: m.state,
                    detail: m.detail,
                })
                .collect(),
        },
    );
    StatusCode::NO_CONTENT.into_response()
}
