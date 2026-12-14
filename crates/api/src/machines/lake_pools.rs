//! Settings → Lake, the lake's pools (core decision 0108), for whoever may
//! do `admin:ManageMachines`: each pool, what the lake says of it now, and
//! taking a pool out. A pool is added with `POST /machines/join-tokens`
//! (`role: lake`, `pool`, `nodes`, `node`). The rules are
//! [`MachinesService`]'s; here HTTP is only translated.
//!
//! | Route                                  | Does                                   |
//! | -------------------------------------- | -------------------------------------- |
//! | `GET /lake/pools`                      | every pool, its space, its decommission |
//! | `POST /lake/pools/{name}/decommission` | the lake moves every object off it      |
//! | `POST /lake/pools/{name}/cancel`       | its decommission stopped, it serves     |
//! | `POST /lake/pools/{name}/remove`       | out of the lake, once complete          |

use application::lake::{Decommission, PoolState};
use application::{LakePoolView, MachinesService, PoolOutError, PoolPhase};
use auth_gateway::Waiting;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use domain::AdminId;
use serde::Serialize;
use utoipa::ToSchema;

use super::{epoch, origin};
use crate::auth::ClientIp;
use crate::error::ApiError;
use crate::session::CurrentSession;

/// The lake's pools.
#[derive(Debug, Serialize, ToSchema)]
pub struct LakePoolsOut {
    /// The move's pool first, then the pools added after it, in order.
    pools: Vec<LakePoolStateOut>,
    /// Why the lake's own state is missing (not reached, or its adapter
    /// does not serve pools); absent when it answered.
    lake_error: Option<String>,
}

/// One pool of the lake.
#[derive(Debug, Serialize, ToSchema)]
pub struct LakePoolStateOut {
    /// `main`, or the name it was planned with.
    name: String,
    /// Its machines' names, in order.
    nodes: Vec<String>,
    /// Each node's data drives, when known.
    drives: Option<u16>,
    /// `main`, `waiting`, `formed`, `decommissioning` or `removed`.
    #[schema(example = "formed")]
    phase: &'static str,
    /// With `waiting`: `not_moved` (the lake has not moved into pools and
    /// this is not the move's pool), `earlier`, `nodes` or `drives`.
    waiting: Option<&'static str>,
    /// With `waiting` for `nodes`: the nodes not approved with their drives.
    waiting_nodes: Vec<String>,
    /// In Unix epoch seconds: when it formed (the main pool: its machine's
    /// approval), its decommission started, it left the lake.
    formed_at: Option<i64>,
    decommission_started_at: Option<i64>,
    removed_at: Option<i64>,
    /// What the lake says of it now; absent when the lake did not answer
    /// or does not run it.
    live: Option<LakePoolLiveOut>,
}

/// A pool as the lake has it now.
#[derive(Debug, Serialize, ToSchema)]
pub struct LakePoolLiveOut {
    /// Its drives, every node's together.
    drives: u32,
    /// Its drives' raw space, free and used, in bytes.
    total_bytes: u64,
    free_bytes: u64,
    used_bytes: u64,
    /// `none`, `running`, `complete`, `failed` or `canceled`.
    #[schema(example = "running")]
    decommission: &'static str,
    /// With a decommission: when it started (RFC 3339), what moved and
    /// what could not.
    started_at: Option<String>,
    objects_moved: Option<u64>,
    bytes_moved: Option<u64>,
    objects_failed: Option<u64>,
    bytes_failed: Option<u64>,
}

impl From<PoolState> for LakePoolLiveOut {
    fn from(p: PoolState) -> Self {
        let progress = p.progress;
        Self {
            drives: p.drives,
            total_bytes: p.total_bytes,
            free_bytes: p.free_bytes,
            used_bytes: p.used_bytes,
            decommission: decommission_word(p.decommission),
            started_at: progress.as_ref().and_then(|g| g.started_at.clone()),
            objects_moved: progress.as_ref().map(|g| g.objects_moved),
            bytes_moved: progress.as_ref().map(|g| g.bytes_moved),
            objects_failed: progress.as_ref().map(|g| g.objects_failed),
            bytes_failed: progress.as_ref().map(|g| g.bytes_failed),
        }
    }
}

fn decommission_word(d: Decommission) -> &'static str {
    match d {
        Decommission::None => "none",
        Decommission::Running => "running",
        Decommission::Complete => "complete",
        Decommission::Failed => "failed",
        Decommission::Canceled => "canceled",
    }
}

/// A pool's phase as the API names it.
pub(crate) fn phase_name(phase: &PoolPhase) -> &'static str {
    match phase {
        PoolPhase::Main => "main",
        PoolPhase::Formed => "formed",
        PoolPhase::Decommissioning => "decommissioning",
        PoolPhase::Removed => "removed",
        PoolPhase::Waiting(_) => "waiting",
    }
}

impl From<LakePoolView> for LakePoolStateOut {
    fn from(v: LakePoolView) -> Self {
        let (phase, waiting, waiting_nodes) = match v.phase {
            PoolPhase::Main => ("main", None, Vec::new()),
            PoolPhase::Formed => ("formed", None, Vec::new()),
            PoolPhase::Decommissioning => ("decommissioning", None, Vec::new()),
            PoolPhase::Removed => ("removed", None, Vec::new()),
            PoolPhase::Waiting(why) => match why {
                Waiting::NotMoved => ("waiting", Some("not_moved"), Vec::new()),
                Waiting::Earlier => ("waiting", Some("earlier"), Vec::new()),
                Waiting::Nodes(nodes) => ("waiting", Some("nodes"), nodes),
                Waiting::Drives => ("waiting", Some("drives"), Vec::new()),
            },
        };
        Self {
            name: v.name,
            nodes: v.nodes,
            drives: v.drives,
            phase,
            waiting,
            waiting_nodes,
            formed_at: v.formed_at.map(epoch),
            decommission_started_at: v.decommission_started_at.map(epoch),
            removed_at: v.removed_at.map(epoch),
            live: v.live.map(LakePoolLiveOut::from),
        }
    }
}

/// `GET /lake/pools`: every pool of the lake, with what the lake says now.
#[utoipa::path(
    get,
    path = "/lake/pools",
    responses(
        (status = 200, description = "The lake's pools", body = LakePoolsOut),
        (status = 401, description = "No valid session"),
        (status = 403, description = "Without admin:ManageMachines"),
    ),
    tag = "machines",
)]
pub async fn pools_handler(State(machines): State<MachinesService>) -> Response {
    match machines.lake_pools().await {
        Ok(view) => Json(LakePoolsOut {
            pools: view.pools.into_iter().map(LakePoolStateOut::from).collect(),
            lake_error: view.lake_error,
        })
        .into_response(),
        Err(e) => error(e),
    }
}

/// `POST /lake/pools/{name}/decommission`: the lake starts moving every
/// object of the pool onto the others.
#[utoipa::path(
    post,
    path = "/lake/pools/{name}/decommission",
    params(("name" = String, Path, description = "The pool's name")),
    responses(
        (status = 200, description = "Started: the pool as the lake has it", body = LakePoolLiveOut),
        (status = 404, description = "No such pool"),
        (status = 409, description = "The main pool, one not formed or removed, or the lake refused it"),
        (status = 502, description = "The lake did not answer"),
    ),
    tag = "machines",
)]
pub async fn decommission_handler(
    State(machines): State<MachinesService>,
    Extension(session): Extension<CurrentSession>,
    Path(name): Path<String>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
) -> Response {
    let (by, from) = (AdminId::new(&session.admin_id), origin(ip, &headers));
    let state = machines.decommission_lake_pool(&name, &by, &from).await;
    live(state)
}

/// `POST /lake/pools/{name}/cancel`: the pool's decommission stops and the
/// pool serves again; what moved stays where it went.
#[utoipa::path(
    post,
    path = "/lake/pools/{name}/cancel",
    params(("name" = String, Path, description = "The pool's name")),
    responses(
        (status = 200, description = "Canceled: the pool as the lake has it", body = LakePoolLiveOut),
        (status = 404, description = "No such pool"),
        (status = 409, description = "The main pool, one not formed or removed, or the lake refused it"),
        (status = 502, description = "The lake did not answer"),
    ),
    tag = "machines",
)]
pub async fn cancel_handler(
    State(machines): State<MachinesService>,
    Extension(session): Extension<CurrentSession>,
    Path(name): Path<String>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
) -> Response {
    let (by, from) = (AdminId::new(&session.admin_id), origin(ip, &headers));
    let state = machines
        .cancel_lake_pool_decommission(&name, &by, &from)
        .await;
    live(state)
}

/// `POST /lake/pools/{name}/remove`: the pool leaves the lake for good once
/// its decommission is complete; its machines can then be retired.
#[utoipa::path(
    post,
    path = "/lake/pools/{name}/remove",
    params(("name" = String, Path, description = "The pool's name")),
    responses(
        (status = 204, description = "Out of the lake"),
        (status = 404, description = "No such pool"),
        (status = 409, description = "Not complete, the main pool, or already removed"),
        (status = 502, description = "The lake did not answer"),
    ),
    tag = "machines",
)]
pub async fn remove_handler(
    State(machines): State<MachinesService>,
    Extension(session): Extension<CurrentSession>,
    Path(name): Path<String>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
) -> Response {
    let (by, from) = (AdminId::new(&session.admin_id), origin(ip, &headers));
    match machines.remove_lake_pool(&name, &by, &from).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => error(e),
    }
}

fn live(state: Result<PoolState, PoolOutError>) -> Response {
    match state {
        Ok(state) => Json(LakePoolLiveOut::from(state)).into_response(),
        Err(e) => error(e),
    }
}

pub(crate) fn error(e: PoolOutError) -> Response {
    let conflict = |code, key| ApiError::conflict(code, key).into_response();
    match e {
        PoolOutError::NotFound => {
            ApiError::not_found(texts::tr!("api.machines.lakePoolNotFound")).into_response()
        }
        PoolOutError::NotAllowed("main") => {
            conflict("lake_pool_main", texts::tr!("api.machines.lakePoolMain"))
        }
        PoolOutError::NotAllowed("not_formed") => conflict(
            "lake_pool_not_formed",
            texts::tr!("api.machines.lakePoolNotFormed"),
        ),
        PoolOutError::NotAllowed("not_complete") => conflict(
            "lake_pool_not_complete",
            texts::tr!("api.machines.lakePoolNotComplete"),
        ),
        PoolOutError::NotAllowed("not_moved") => {
            conflict("lake_not_moved", texts::tr!("api.machines.lakeNotMoved"))
        }
        PoolOutError::NotAllowed("last") => {
            conflict("lake_pool_last", texts::tr!("api.machines.lakePoolLast"))
        }
        PoolOutError::NotAllowed("no_room") => conflict(
            "lake_pool_no_room",
            texts::tr!("api.machines.lakePoolNoRoom"),
        ),
        PoolOutError::NotAllowed("rebalancing" | "running") => conflict(
            "lake_rebalancing",
            texts::tr!("api.machines.lakeRebalancing"),
        ),
        PoolOutError::NotAllowed("decommissioning") => conflict(
            "lake_decommissioning",
            texts::tr!("api.machines.lakeDecommissioning"),
        ),
        PoolOutError::NotAllowed("leaving") => conflict(
            "lake_pool_leaving",
            texts::tr!("api.machines.lakePoolLeaving"),
        ),
        PoolOutError::NotAllowed("one_pool" | "even") => {
            conflict("lake_pools_even", texts::tr!("api.machines.lakePoolsEven"))
        }
        PoolOutError::NotAllowed(_) => conflict(
            "lake_pool_removed",
            texts::tr!("api.machines.lakePoolRemoved"),
        ),
        PoolOutError::Lake(e) if e.retryable() => ApiError::bad_gateway(
            "lake_unreachable",
            texts::tr!(
                "api.machines.lakePoolLakeUnreachable",
                detail = e.to_string()
            ),
        )
        .into_response(),
        PoolOutError::Lake(e) => conflict(
            "lake_refused",
            texts::tr!("api.machines.lakePoolLakeRefused", detail = e.to_string()),
        ),
        PoolOutError::Unavailable => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "no_lake_admin",
            texts::tr!("api.machines.lakeAdminUnavailable"),
        )
        .into_response(),
        PoolOutError::Backend(e) => ApiError::internal(format!("lake pools: {e}")).into_response(),
    }
}
