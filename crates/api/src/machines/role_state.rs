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
//!   kept to 4 KB here), which the update's outcome quotes; and `"node":
//!   {"version", "sha256", "self_update", "failed"?: {"sha256", "reason"}}`,
//!   its qd-node (gap 6 of the update tests); and `"clock": {"unix_ms",
//!   "synchronized"?}`, the machine's clock as it sent the report and
//!   whether its time service says it is synchronised, which the core
//!   compares with its own as the report arrives (2026-12-24).
//! - The GET's answer carries `"node": {"sha256"}`, the qd-node this core
//!   serves; `GET /internal/machines/qd-node` (same certificate) serves it:
//!   a node agent that replaces itself takes it when it is not the one it
//!   runs, checking that SHA-256.
//! - The GET's answer carries `"revoked": ["<hex serial>", …]`, the
//!   certificates of the CA that must not pass any more and have not ended
//!   (sdk decision 0034, amendment of 2026-12-10): the node agent keeps them
//!   in `revoked-serials` beside the machine's certificate, in every
//!   module's copy, for what checks certificates without the core (the
//!   lake's backups path). Always there, empty when none: a node agent that
//!   got the list knows it is current.
//! - The GET's answer carries `"revoked_before": [{"role", "machine",
//!   "before"}]` too (sdk decision 0034, third amendment of 2026-12-10): a
//!   machine signed again on the spot (a restored master's machine and
//!   agent) has every certificate that starts before `before` (Unix
//!   seconds) revoked, also one the restored records never knew; the node
//!   agent keeps them in `revoked-before`. Always there, empty when none.
//! - `GET /internal/machines/revoked`: `{"revoked": […], "revoked_before":
//!   […]}` alone, for an approved machine that follows no role (the
//!   master's node, whose copies the update agent hands the master's
//!   modules); not counted as a role's ask.
//! - Both answers carry `"renew": "<unix seconds>"` while a person asked
//!   the machine to renew its certificate now (`qd renew`, 2026-12-11) and
//!   it has not: its node agent renews at once, once per such value.
//! - On a lake machine that is a DRBD node of the lake (core decision
//!   0109), the GET's answer carries `"lake"`
//!   ([`super::lake_drbd::spec_json`]) and the report `"lake"`, its
//!   `qd-lake-drbd status` (kept at most 32 KB); `GET
//!   /internal/machines/lake-drbd` serves the tool, whose SHA-256 the spec
//!   names.

use application::{
    ClockReport, MachinesService, ModuleRun, NodeReport, RoleReport, UpdatesService,
};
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
/// The qd-node this core serves, for an approved machine's node agent to
/// replace itself with (gap 6 of the update tests).
pub const NODE_PATH: &str = "/internal/machines/qd-node";
/// The revoked certificates alone, for a machine that does not follow a
/// role (the master's node).
pub const REVOKED_PATH: &str = "/internal/machines/revoked";
/// The lake's DRBD tool this core serves (core decision 0109).
pub const LAKE_TOOL_PATH: &str = "/internal/machines/lake-drbd";
/// The largest `lake` report kept.
const LAKE_REPORT_LIMIT: usize = 32 * 1024;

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
        .route(NODE_PATH, get(node_handler))
        .route(REVOKED_PATH, get(revoked_handler))
        .route(LAKE_TOOL_PATH, get(lake_tool_handler))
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
    /// What its node agent says of itself (one older than gap 6 says
    /// nothing).
    #[serde(default)]
    node: Option<Node>,
    /// A DRBD node of the lake: its `qd-lake-drbd status`.
    #[serde(default)]
    lake: Option<serde_json::Value>,
    /// Its clock when it sent the report (one older than 2026-12-24 says
    /// nothing).
    #[serde(default)]
    clock: Option<Clock>,
}

#[derive(Deserialize)]
struct Clock {
    /// The machine's clock, Unix milliseconds.
    unix_ms: i64,
    #[serde(default)]
    synchronized: Option<bool>,
}

#[derive(Deserialize)]
struct Node {
    #[serde(default)]
    version: String,
    sha256: String,
    #[serde(default)]
    self_update: bool,
    #[serde(default)]
    failed: Option<NodeFailed>,
}

#[derive(Deserialize)]
struct NodeFailed {
    sha256: String,
    #[serde(default)]
    reason: String,
}

/// At most this many characters of what a machine says of its qd-node.
const NODE_TEXT: usize = 512;

fn bounded(s: &str) -> String {
    s.chars().take(NODE_TEXT).collect()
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
    let lake = match super::role_values::LakeReach::now(&machines, &all).await {
        Ok(lake) => lake,
        Err(e) => {
            tracing::error!("role-state: the lake's DRBD: {e:?}");
            return unavailable();
        }
    };
    let hosts = super::role_values::hosts(&machine, &all, &lake);
    // A DRBD node of the lake: what the resource is now.
    let mut drbd = None;
    if auth_gateway::is_lake_node(&machine) {
        let master = super::lake_drbd::master(&all);
        let master = master.as_ref().map(|(n, a)| (n.as_str(), a.as_str()));
        match machines.lake_drbd_spec(&machine, &all, master).await {
            Ok(spec) => {
                let tool = machines.lake_tool().map(|t| t.sha256);
                drbd =
                    spec.map(|s| super::lake_drbd::spec_json(&s, &machine.name, tool.as_deref()));
            }
            Err(e) => {
                tracing::error!("role-state: the lake's DRBD spec: {e:?}");
                return unavailable();
            }
        }
    }
    // A lake machine's revision covers the lake's pools (as the registry's
    // answer does), so a pool formed reaches every node within a minute.
    let mut pools = std::collections::BTreeMap::new();
    if matches!(
        machine.role,
        auth_gateway::MachineRole::Lake | auth_gateway::MachineRole::LakeReplica
    ) {
        match machines.lake_layout(&all).await {
            Ok(layout) => pools = MachinesService::lake_pool_values(&machine, &layout),
            Err(e) => {
                tracing::error!("role-state: the lake's pools: {e:?}");
                return unavailable();
            }
        }
    }
    let (revoked, revoked_before) = match revocations(&machines).await {
        Ok(both) => both,
        Err(e) => {
            tracing::error!("role-state: the revoked certificates: {e}");
            return unavailable();
        }
    };
    // The qd-node this core serves: a node agent that replaces itself
    // takes it when it is not the one it runs.
    let node = machines
        .node_binary()
        .map(|n| json!({ "sha256": n.sha256 }));
    match updates.role_revision(machine.role.as_str()).await {
        Ok(revision) => {
            let revision = revision.map(|r| application::machine_revision(&r, &pools));
            let mut answer = json!({
                "revision": revision,
                "machines": hosts,
                "revoked": revoked,
                "revoked_before": revoked_before,
            });
            if let Some(node) = node {
                answer["node"] = node;
            }
            if let Some(drbd) = drbd {
                answer["lake"] = drbd;
            }
            if let Some(asked) = renewal_asked(&machines, &machine).await {
                answer["renew"] = json!(asked);
            }
            Json(answer).into_response()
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
    // The core's clock as the report arrives, before anything is read.
    let arrived = chrono::Utc::now();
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
    if let Some(lake) = report.lake.as_ref().filter(|l| l.is_object()) {
        if lake.to_string().len() <= LAKE_REPORT_LIMIT {
            if let Err(e) = machines.report_lake_drbd(&machine, lake).await {
                tracing::warn!(machine = %machine.name, "role-state: the lake's DRBD report: {e:?}");
            }
        } else {
            tracing::warn!(machine = %machine.name, "role-state: a lake DRBD report over 32 KB, not kept");
        }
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
            node: report.node.filter(|n| hex(&n.sha256)).map(|n| NodeReport {
                version: bounded(&n.version),
                sha256: n.sha256.to_ascii_lowercase(),
                self_update: n.self_update,
                failed: n
                    .failed
                    .filter(|f| hex(&f.sha256))
                    .map(|f| (f.sha256.to_ascii_lowercase(), bounded(&f.reason))),
            }),
            clock: report
                .clock
                .map(|c| ClockReport::at(c.unix_ms, arrived, c.synchronized)),
        },
    );
    StatusCode::NO_CONTENT.into_response()
}

/// `GET /internal/machines/qd-node`: the node agent's binary this core
/// serves, to an approved machine presenting its certificate; its SHA-256
/// is in the machine's `role-state` answer, which it checks.
async fn node_handler(
    State((machines, _)): State<(MachinesService, UpdatesService)>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    presented: Result<MachineCertificate, ClientCertificateError>,
) -> Response {
    if let Err(refused) = approved(&machines, presented, ip, &headers).await {
        return *refused;
    }
    let Some(node) = machines.node_binary() else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "this core serves no qd-node" })),
        )
            .into_response();
    };
    let mut response = (
        [
            (axum::http::header::CONTENT_TYPE, "application/octet-stream"),
            (axum::http::header::CACHE_CONTROL, "no-store"),
        ],
        node.bytes.as_ref().clone(),
    )
        .into_response();
    if let Ok(sha) = axum::http::HeaderValue::from_str(&node.sha256) {
        response.headers_mut().insert("x-content-sha256", sha);
    }
    response
}

/// `GET /internal/machines/lake-drbd`: the lake's DRBD tool this core
/// serves, to an approved machine presenting its certificate; its SHA-256
/// is in a lake machine's `role-state` answer, which it checks.
async fn lake_tool_handler(
    State((machines, _)): State<(MachinesService, UpdatesService)>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    presented: Result<MachineCertificate, ClientCertificateError>,
) -> Response {
    if let Err(refused) = approved(&machines, presented, ip, &headers).await {
        return *refused;
    }
    let Some(tool) = machines.lake_tool() else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "this core serves no lake DRBD tool" })),
        )
            .into_response();
    };
    let mut response = (
        [
            (axum::http::header::CONTENT_TYPE, "text/x-shellscript"),
            (axum::http::header::CACHE_CONTROL, "no-store"),
        ],
        tool.bytes.as_ref().clone(),
    )
        .into_response();
    if let Ok(sha) = axum::http::HeaderValue::from_str(&tool.sha256) {
        response.headers_mut().insert("x-content-sha256", sha);
    }
    response
}

/// The revoked serials and the machines' revoked moments, as the node
/// agents keep them.
async fn revocations(
    machines: &MachinesService,
) -> Result<(Vec<String>, Vec<serde_json::Value>), String> {
    let serials = machines
        .revoked_certificates()
        .await
        .map_err(|e| format!("{e:?}"))?
        .into_iter()
        .map(|r| r.serial)
        .collect();
    let before = machines
        .revoked_before()
        .await
        .map_err(|e| format!("{e:?}"))?
        .into_iter()
        .map(|r| {
            let at = r
                .before
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            json!({ "role": r.role.as_str(), "machine": r.machine_name, "before": at })
        })
        .collect();
    Ok((serials, before))
}

/// `GET /internal/machines/revoked`: the revoked certificates, to an
/// approved machine presenting its certificate.
async fn revoked_handler(
    State((machines, _)): State<(MachinesService, UpdatesService)>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    presented: Result<MachineCertificate, ClientCertificateError>,
) -> Response {
    let machine = match approved(&machines, presented, ip, &headers).await {
        Ok(machine) => machine,
        Err(refused) => return *refused,
    };
    match revocations(&machines).await {
        Ok((revoked, revoked_before)) => {
            let mut answer = json!({ "revoked": revoked, "revoked_before": revoked_before });
            if let Some(asked) = renewal_asked(&machines, &machine).await {
                answer["renew"] = json!(asked);
            }
            Json(answer).into_response()
        }
        Err(e) => {
            tracing::error!("revoked: the revoked certificates: {e}");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": "try again later" })),
            )
                .into_response()
        }
    }
}

/// The renewal asked of `machine`, as its node agent keeps it; none when
/// it cannot be read (asked again in a minute).
async fn renewal_asked(
    machines: &MachinesService,
    machine: &auth_gateway::Machine,
) -> Option<String> {
    match machines.renewal_asked(machine).await {
        Ok(asked) => asked.map(|at| at.to_string()),
        Err(e) => {
            tracing::warn!(machine = %machine.name, "the renewal asked of it: {e:?}");
            None
        }
    }
}
