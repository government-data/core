//! Settings → Lake, the lake's move into pools and its rebalance (core
//! decision 0110), for whoever may do `admin:ManageMachines`. The rules
//! are [`MachinesService`]'s; here HTTP is only translated.
//!
//! | Route                       | Does                                           |
//! | --------------------------- | ---------------------------------------------- |
//! | `GET /lake/move`            | the move (newest), and the lake's size advice  |
//! | `POST /lake/move`           | the move asked: its pool of four planned       |
//! | `POST /lake/move/abort`     | given up before the switch                     |
//! | `GET /lake/rebalance`       | the rebalance and the pools' spread            |
//! | `POST /lake/rebalance/start`| started, when the pools are apart              |
//! | `POST /lake/rebalance/stop` | asked to stop                                  |
//!
//! The pool's nodes join with `POST /machines/join-tokens` (`role: lake`,
//! `pool`, `node`).

use application::lake::Rebalance;
use application::{MachinesService, MoveError, PoolOutError, REBALANCE_THRESHOLD};
use auth_gateway::LakeMove;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use domain::AdminId;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::{epoch, invalid, origin};
use crate::auth::ClientIp;
use crate::error::ApiError;
use crate::session::CurrentSession;

/// The lake's size at which Settings → Lake advises the move (bytes used
/// on its disk): `LAKE_MOVE_ADVISE_BYTES`, else 4 TiB.
pub fn advise_bytes() -> u64 {
    std::env::var("LAKE_MOVE_ADVISE_BYTES")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(4 << 40)
}

/// The move and the advice.
#[derive(Debug, Serialize, ToSchema)]
pub struct LakeMoveOut {
    /// The newest move, aborted or not; absent when none was asked.
    #[serde(rename = "move")]
    current: Option<LakeMoveStateOut>,
    /// The bytes used on the lake's disk now (the fullest fresh DRBD
    /// report), when known.
    lake_bytes: Option<u64>,
    /// The size at which the move is advised.
    advise_bytes: u64,
    /// A pool leaving the lake of pools now (writes paused while its
    /// catalog is kept and made again on the pools left).
    leaving: Option<LakeLeavingOut>,
}

/// A pool leaving the lake of pools.
#[derive(Debug, Serialize, ToSchema)]
pub struct LakeLeavingOut {
    pool: String,
    /// `pausing` (writes paused, the catalog to keep) or `kept` (the pool
    /// left; the catalog is made again once the lake serves without it).
    state: &'static str,
    /// In Unix epoch seconds.
    paused_at: i64,
    /// Its last step's error while it stands.
    error: Option<String>,
}

/// One move.
#[derive(Debug, Serialize, ToSchema)]
pub struct LakeMoveStateOut {
    pool: String,
    /// `planned`, `replicating`, `frozen`, `switched`, `done` or `aborted`.
    #[schema(example = "replicating")]
    state: &'static str,
    /// In Unix epoch seconds.
    started_at: i64,
    updated_at: i64,
    frozen_at: Option<i64>,
    switched_at: Option<i64>,
    /// What its last step found, and its last error while it stands.
    progress: Option<String>,
    error: Option<String>,
}

impl From<LakeMove> for LakeMoveStateOut {
    fn from(m: LakeMove) -> Self {
        Self {
            pool: m.pool,
            state: m.state.as_str(),
            started_at: epoch(m.started_at),
            updated_at: epoch(m.updated_at),
            frozen_at: m.frozen_at.map(epoch),
            switched_at: m.switched_at.map(epoch),
            progress: m.progress,
            error: m.error,
        }
    }
}

/// A move asked: its pool's name and its four nodes.
#[derive(Debug, Deserialize, ToSchema)]
pub struct LakeMoveIn {
    pool: String,
    nodes: Vec<String>,
}

/// `GET /lake/move`.
#[utoipa::path(
    get,
    path = "/lake/move",
    responses(
        (status = 200, description = "The move and the advice", body = LakeMoveOut),
        (status = 401, description = "No valid session"),
        (status = 403, description = "Without admin:ManageMachines"),
    ),
    tag = "machines",
)]
pub async fn move_handler(State(machines): State<MachinesService>) -> Response {
    let current = match machines.lake_move().await {
        Ok(m) => m,
        Err(MoveError::Unavailable) => None,
        Err(e) => return move_error(e),
    };
    let lake_bytes = match machines.list().await {
        Ok(all) => match machines.lake_drbd_view(&all).await {
            Ok(view) => lake_used(&view),
            Err(_) => None,
        },
        Err(_) => None,
    };
    let leaving = machines.lake_pool_leaving().await.ok().flatten();
    Json(LakeMoveOut {
        current: current.map(LakeMoveStateOut::from),
        lake_bytes,
        advise_bytes: advise_bytes(),
        leaving: leaving.map(|h| LakeLeavingOut {
            pool: h.pool,
            state: h.state.as_str(),
            paused_at: epoch(h.paused_at),
            error: h.error,
        }),
    })
    .into_response()
}

/// The bytes used on the lake's disk: the most a fresh report says.
fn lake_used(view: &application::LakeDrbdView) -> Option<u64> {
    super::lake_drbd::disks_json(view)
        .iter()
        .filter(|d| d["stale"] != true)
        .filter_map(|d| {
            let total = d["fs_bytes"].as_u64()?;
            Some(total.saturating_sub(d["fs_free_bytes"].as_u64()?))
        })
        .max()
}

/// `POST /lake/move`: the move asked.
#[utoipa::path(
    post,
    path = "/lake/move",
    request_body = LakeMoveIn,
    responses(
        (status = 201, description = "Asked: it waits for its pool's nodes", body = LakeMoveStateOut),
        (status = 409, description = "One under way or done (lake_moving, lake_moved), or no lake machine (lake_move_no_lake)"),
        (status = 422, description = "The pool's name, or not four distinct consecutive nodes, or nodes taken"),
    ),
    tag = "machines",
)]
pub async fn start_move_handler(
    State(machines): State<MachinesService>,
    Extension(session): Extension<CurrentSession>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(body): Json<LakeMoveIn>,
) -> Response {
    let (by, from) = (AdminId::new(&session.admin_id), origin(ip, &headers));
    let started = machines.start_lake_move(&body.pool, &body.nodes, &by, &from);
    match started.await {
        Ok(m) => (StatusCode::CREATED, Json(LakeMoveStateOut::from(m))).into_response(),
        Err(e) => move_error(e),
    }
}

/// `POST /lake/move/abort`: the move given up before the switch.
#[utoipa::path(
    post,
    path = "/lake/move/abort",
    responses(
        (status = 200, description = "Given up: the lake stays where it was", body = LakeMoveStateOut),
        (status = 409, description = "None under way, or switched already"),
        (status = 502, description = "The lake did not answer: the replication not removed"),
    ),
    tag = "machines",
)]
pub async fn abort_move_handler(
    State(machines): State<MachinesService>,
    Extension(session): Extension<CurrentSession>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
) -> Response {
    let (by, from) = (AdminId::new(&session.admin_id), origin(ip, &headers));
    match machines.abort_lake_move(&by, &from).await {
        Ok(m) => Json(LakeMoveStateOut::from(m)).into_response(),
        Err(e) => move_error(e),
    }
}

/// The rebalance and the pools' spread.
#[derive(Debug, Serialize, ToSchema)]
pub struct LakeRebalanceOut {
    started: bool,
    running: bool,
    /// The largest difference of two serving pools' used shares, 0 to 1.
    spread: f64,
    /// The spread above which one may start.
    threshold: f64,
    /// Why a start is refused now: `running`, `decommissioning`,
    /// `one_pool` or `even`; absent when it would be taken.
    refusal: Option<&'static str>,
    pools: Vec<LakeRebalancePoolOut>,
}

/// One pool in a rebalance.
#[derive(Debug, Serialize, ToSchema)]
pub struct LakeRebalancePoolOut {
    index: u32,
    status: String,
    used: f64,
    objects_moved: u64,
    bytes_moved: u64,
}

fn rebalance_out(r: Rebalance, spread: f64, refusal: Option<&'static str>) -> LakeRebalanceOut {
    LakeRebalanceOut {
        started: r.started,
        running: r.running,
        spread,
        threshold: REBALANCE_THRESHOLD,
        refusal,
        pools: r
            .pools
            .into_iter()
            .map(|p| LakeRebalancePoolOut {
                index: p.index,
                status: p.status,
                used: p.used,
                objects_moved: p.objects_moved,
                bytes_moved: p.bytes_moved,
            })
            .collect(),
    }
}

/// `GET /lake/rebalance`.
#[utoipa::path(
    get,
    path = "/lake/rebalance",
    responses(
        (status = 200, description = "The rebalance", body = LakeRebalanceOut),
        (status = 409, description = "The lake has not moved into pools (lake_not_moved)"),
        (status = 502, description = "The lake did not answer"),
    ),
    tag = "machines",
)]
pub async fn rebalance_handler(State(machines): State<MachinesService>) -> Response {
    match machines.lake_rebalance().await {
        Ok(v) => Json(rebalance_out(v.rebalance, v.spread, v.refusal)).into_response(),
        Err(e) => super::lake_pools::error(e),
    }
}

/// `POST /lake/rebalance/start`.
#[utoipa::path(
    post,
    path = "/lake/rebalance/start",
    responses(
        (status = 200, description = "Started", body = LakeRebalanceOut),
        (status = 409, description = "Running already, a pool decommissions, one pool, the pools even, or not moved"),
        (status = 502, description = "The lake did not answer"),
    ),
    tag = "machines",
)]
pub async fn rebalance_start_handler(
    State(machines): State<MachinesService>,
    Extension(session): Extension<CurrentSession>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
) -> Response {
    set_rebalance(machines, session, ip, headers, true).await
}

/// `POST /lake/rebalance/stop`.
#[utoipa::path(
    post,
    path = "/lake/rebalance/stop",
    responses(
        (status = 200, description = "Asked to stop (or none ran)", body = LakeRebalanceOut),
        (status = 409, description = "The lake has not moved into pools"),
        (status = 502, description = "The lake did not answer"),
    ),
    tag = "machines",
)]
pub async fn rebalance_stop_handler(
    State(machines): State<MachinesService>,
    Extension(session): Extension<CurrentSession>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
) -> Response {
    set_rebalance(machines, session, ip, headers, false).await
}

async fn set_rebalance(
    machines: MachinesService,
    session: CurrentSession,
    ip: String,
    headers: HeaderMap,
    start: bool,
) -> Response {
    let (by, from) = (AdminId::new(&session.admin_id), origin(ip, &headers));
    match machines.set_lake_rebalance(start, &by, &from).await {
        Ok(r) => {
            let used = r.pools.iter().map(|p| p.used);
            let max = used.clone().fold(0.0_f64, f64::max);
            let spread = if r.pools.len() < 2 {
                0.0
            } else {
                max - used.fold(1.0_f64, f64::min)
            };
            Json(rebalance_out(r, spread, None)).into_response()
        }
        Err(e) => super::lake_pools::error(e),
    }
}

fn move_error(e: MoveError) -> Response {
    let conflict = |code, key| ApiError::conflict(code, key).into_response();
    match e {
        MoveError::NotAllowed("moving") => {
            conflict("lake_moving", texts::tr!("api.machines.lakeMoving"))
        }
        MoveError::NotAllowed("moved") => {
            conflict("lake_moved", texts::tr!("api.machines.lakeMoved"))
        }
        MoveError::NotAllowed("no_lake") => conflict(
            "lake_move_no_lake",
            texts::tr!("api.machines.lakeMoveNoLake"),
        ),
        MoveError::NotAllowed(_) => conflict(
            "lake_move_not_abortable",
            texts::tr!("api.machines.lakeMoveNotAbortable"),
        ),
        MoveError::Invalid("pool") => invalid("pool", texts::tr!("api.machines.lakePoolName")),
        MoveError::Invalid(_) => invalid("nodes", texts::tr!("api.machines.lakePoolNodes")),
        MoveError::Lake(e) => super::lake_pools::error(PoolOutError::Lake(e)),
        MoveError::Unavailable => super::lake_pools::error(PoolOutError::Unavailable),
        MoveError::Backend(e) => ApiError::internal(format!("lake move: {e}")).into_response(),
    }
}
