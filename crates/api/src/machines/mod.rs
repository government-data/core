//! Settings → Machines, the installation's machines (decisions 0029 and
//! 0066), for whoever may do `admin:ManageMachines`:
//!
//! | Route                            | Does                                        |
//! | -------------------------------- | ------------------------------------------- |
//! | `GET /machines`                  | every machine, retired ones too             |
//! | `GET /machines/metrics`          | their charts' series, from Mimir            |
//! | `POST /machines/join-tokens`     | a token for one machine to join, shown once |
//! | `POST /machines/{id}/approve`    | a pending machine takes work                |
//! | `POST /machines/{id}/drain`      | it finishes what it has and gets no more    |
//! | `POST /machines/{id}/retire`     | it is out, its certificate refused          |
//!
//! And Settings → Lake: what the main lake ([`lake_main`]) and the
//! replica ([`lake_replica`]) answer, the replication of a lake not on
//! DRBD ([`lake_replication`]), the lake's disk under DRBD and its
//! replicas ([`lake_drbd`]) and the lake's pools ([`lake_pools`]).
//!
//! And, without a session, what a new machine is installed with
//! ([`install`]), the route a machine joins with ([`join`]), the one it
//! renews its certificate with ([`renew`]) and the one an expired machine
//! recovers it with ([`recover`]), the lake's gate ([`lake`]) and Grafana's alerts
//! ([`alerts`]). The rules are [`MachinesService`]'s; here HTTP is only
//! translated.

pub mod alerts;
pub mod install;
pub mod join;
pub mod join_roles;
pub mod lake;
pub mod lake_data;
pub mod lake_drbd;
pub mod lake_main;
pub mod lake_move;
pub mod lake_pools;
pub mod lake_replica;
pub mod lake_replication;
pub mod lifecycle;
pub mod metrics;
pub mod recover;
pub mod registry;
pub mod renew;
pub mod role_backups;
pub mod role_state;
pub mod role_values;

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use application::{MachinesError, MachinesService, Origin};
use auth_gateway::{Machine, MachineRole, SessionService};
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use domain::AdminId;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::auth::ClientIp;
use crate::error::ApiError;
use crate::rbac::require_action;
use crate::session::{require_session, CurrentSession};

/// Mount the administrators' routes for machines.
pub fn routes(machines: MachinesService, sessions: SessionService) -> Router {
    Router::new()
        .route("/machines", get(list_machines_handler))
        .route("/machines/metrics", get(metrics::metrics_handler))
        .route("/machines/join-tokens", post(issue_token_handler))
        .route("/machines/{id}/approve", post(lifecycle::approve_handler))
        .route("/machines/{id}/drain", post(lifecycle::drain_handler))
        .route("/machines/{id}/retire", post(lifecycle::retire_handler))
        .route(
            "/lake/replica/state",
            get(lake_replica::replica_state_handler),
        )
        .route(
            "/lake/replication",
            get(lake_replication::replication_handler),
        )
        .route("/lake/main/state", get(lake_main::main_state_handler))
        .route("/lake/pools", get(lake_pools::pools_handler))
        .route(
            "/lake/data-buckets",
            get(lake_data::data_buckets_handler).post(lake_data::mark_data_bucket_handler),
        )
        .route(
            "/lake/data-buckets/{bucket}",
            axum::routing::delete(lake_data::unmark_data_bucket_handler),
        )
        .route(
            "/lake/data-buckets/{bucket}/layers",
            post(lake_data::mark_layers_handler),
        )
        .route(
            "/lake/pools/{name}/decommission",
            post(lake_pools::decommission_handler),
        )
        .route(
            "/lake/pools/{name}/cancel",
            post(lake_pools::cancel_handler),
        )
        .route(
            "/lake/pools/{name}/remove",
            post(lake_pools::remove_handler),
        )
        .route(
            "/lake/move",
            get(lake_move::move_handler).post(lake_move::start_move_handler),
        )
        .route("/lake/move/abort", post(lake_move::abort_move_handler))
        .route("/lake/rebalance", get(lake_move::rebalance_handler))
        .route(
            "/lake/rebalance/start",
            post(lake_move::rebalance_start_handler),
        )
        .route(
            "/lake/rebalance/stop",
            post(lake_move::rebalance_stop_handler),
        )
        .route("/lake/drbd", get(lake_drbd::lake_drbd_handler))
        .route(
            "/lake/drbd/address",
            axum::routing::put(lake_drbd::lake_drbd_address_handler),
        )
        .route(
            "/lake/drbd/nodes/{name}/evict",
            post(lake_drbd::lake_drbd_evict_handler),
        )
        .route(
            "/lake/drbd/nodes/{name}/remove",
            post(lake_drbd::lake_drbd_remove_handler),
        )
        .with_state(machines)
        .layer(axum::middleware::from_fn_with_state(
            iam::catalog::MANAGE_MACHINES,
            require_action,
        ))
        .layer(axum::middleware::from_fn_with_state(
            sessions,
            require_session,
        ))
}

/// One machine.
#[derive(Debug, Serialize, ToSchema)]
pub struct MachineOut {
    id: String,
    /// Its certificate's `CN`.
    name: String,
    /// `worker`, `trino-coordinator`, `trino-worker`, `lake`,
    /// `lake-replica`, `app` (the application VM) or `updater`: its certificate's `OU`.
    role: String,
    pool: Option<String>,
    /// `pending`, `approved`, `draining` or `retired`.
    state: String,
    /// What its agent reports running.
    version: Option<String>,
    /// The serial of the certificate in use (lowercase hex).
    cert_serial: Option<String>,
    /// When that certificate ends, in Unix epoch seconds.
    cert_not_after: Option<i64>,
    /// A renewed certificate it has not presented yet: accepted too, and the
    /// one in use once presented.
    cert_serial_next: Option<String>,
    /// In Unix epoch seconds, as the other times.
    created_at: i64,
    approved_at: Option<i64>,
    retired_at: Option<i64>,
    /// The data drives it said it has when it joined (a lake machine's).
    drives: Option<u16>,
}

impl From<Machine> for MachineOut {
    fn from(m: Machine) -> Self {
        Self {
            id: m.id.as_str().to_string(),
            name: m.name,
            role: m.role.as_str().to_string(),
            pool: m.pool,
            state: m.state.as_str().to_string(),
            version: m.version,
            cert_serial: m.cert_serial,
            cert_not_after: m.cert_not_after.map(epoch),
            cert_serial_next: m.cert_serial_next,
            created_at: epoch(m.created_at),
            approved_at: m.approved_at.map(epoch),
            retired_at: m.retired_at.map(epoch),
            drives: m.drives,
        }
    }
}

/// A pool added to the lake beside its first, as planned.
#[derive(Debug, Serialize, ToSchema)]
pub struct LakePoolOut {
    name: String,
    /// Its nodes' names, in order.
    nodes: Vec<String>,
    /// When every node was approved with the same drives and the lake took
    /// it, in Unix epoch seconds; absent while it waits.
    formed_at: Option<i64>,
    /// Each node's drives, once formed.
    drives: Option<u16>,
    /// When its decommission was started, while not canceled, in Unix
    /// epoch seconds.
    decommission_started_at: Option<i64>,
    /// When it left the lake after its decommission, in Unix epoch seconds.
    removed_at: Option<i64>,
}

impl From<auth_gateway::PoolPlan> for LakePoolOut {
    fn from(p: auth_gateway::PoolPlan) -> Self {
        Self {
            name: p.name,
            nodes: p.nodes,
            formed_at: p.formed.map(|f| epoch(f.at)),
            drives: p.formed.map(|f| f.drives),
            decommission_started_at: p.decommissioning.map(epoch),
            removed_at: p.removed.map(epoch),
        }
    }
}

/// The machines, and whether new ones can join.
#[derive(Debug, Serialize, ToSchema)]
pub struct MachinesOut {
    machines: Vec<MachineOut>,
    /// The pools added to the lake beside its first, in order.
    lake_pools: Vec<LakePoolOut>,
    /// `false` while the installation has no CA: no token can be issued.
    can_join: bool,
}

/// What a join token is for.
#[derive(Debug, Deserialize, ToSchema)]
pub struct JoinTokenIn {
    /// The role of the machine that joins with it.
    #[schema(example = "worker")]
    role: String,
    /// For a `lake` machine of a pool added to the lake beside its first:
    /// the pool's name (not `main`). A pool not planned yet is planned with
    /// `nodes`.
    #[serde(default)]
    pool: Option<String>,
    /// The pool's nodes' names in order, one name with consecutive numbers
    /// when several (`lake-3`, `lake-4`); required for a pool not planned
    /// yet, and then its nodes for good.
    #[serde(default)]
    nodes: Option<Vec<String>>,
    /// The node of `pool` this token is for: only a machine of that name
    /// joins with it.
    #[serde(default)]
    node: Option<String>,
}

/// A join token: shown here once, never again.
#[derive(Debug, Serialize, ToSchema)]
pub struct JoinTokenOut {
    token: String,
    role: String,
    /// When it stops working (an hour), in Unix epoch seconds.
    expires_at: i64,
    /// The command that installs the machine, with its hashes; absent for
    /// a role nothing installs yet, or without an HTTPS public address.
    install: Option<install::JoinCommandOut>,
}

/// `GET /machines`: every machine, by name.
#[utoipa::path(
    get,
    path = "/machines",
    responses(
        (status = 200, description = "The machines", body = MachinesOut),
        (status = 401, description = "No valid session"),
        (status = 403, description = "Without admin:ManageMachines"),
    ),
    tag = "machines",
)]
pub async fn list_machines_handler(State(machines): State<MachinesService>) -> Response {
    let plans = match machines.pool_plans().await {
        Ok(plans) => plans,
        Err(e) => return error(e),
    };
    match machines.list().await {
        Ok(list) => Json(MachinesOut {
            machines: list.into_iter().map(MachineOut::from).collect(),
            lake_pools: plans.into_iter().map(LakePoolOut::from).collect(),
            can_join: machines.can_join(),
        })
        .into_response(),
        Err(e) => error(e),
    }
}

/// `POST /machines/join-tokens`: a token for one machine of a role to join,
/// for an hour.
#[utoipa::path(
    post,
    path = "/machines/join-tokens",
    request_body = JoinTokenIn,
    responses(
        (status = 201, description = "The token, shown once", body = JoinTokenOut),
        (status = 403, description = "Without admin:ManageMachines, or missing CSRF header"),
        (status = 422, description = "Unknown role"),
        (status = 503, description = "The installation has no CA"),
    ),
    tag = "machines",
)]
pub async fn issue_token_handler(
    State(machines): State<MachinesService>,
    Extension(session): Extension<CurrentSession>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(body): Json<JoinTokenIn>,
) -> Response {
    let Some(role) = MachineRole::parse(&body.role) else {
        return invalid("role", texts::tr!("api.machines.invalidRole"));
    };
    let by = AdminId::new(&session.admin_id);
    let from = origin(ip, &headers);
    let issued = match (body.pool.as_deref(), role) {
        (None, _) => machines.issue_join_token(role, &by, &from).await,
        (Some(pool), MachineRole::Lake) => {
            let Some(node) = body.node.as_deref() else {
                return invalid("node", texts::tr!("api.machines.lakePoolNode"));
            };
            let nodes = body.nodes.as_deref();
            machines
                .issue_lake_pool_token(pool, nodes, node, &by, &from)
                .await
        }
        (Some(_), _) => return invalid("pool", texts::tr!("api.machines.lakePoolRole")),
    };
    match issued {
        Ok(t) => (
            StatusCode::CREATED,
            Json(JoinTokenOut {
                install: machines.join_command(&t).map(Into::into),
                token: t.token,
                role: t.role.as_str().to_string(),
                expires_at: epoch(t.expires_at),
            }),
        )
            .into_response(),
        Err(e) => error(e),
    }
}

/// Where a request came from, for the audit log.
pub(crate) fn origin(ip: String, headers: &HeaderMap) -> Origin {
    let user_agent = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    Origin { ip, user_agent }
}

pub(crate) fn invalid(field: &str, message: String) -> Response {
    let fields = BTreeMap::from([(field.to_string(), message)]);
    ApiError::validation(fields).into_response()
}

pub(crate) fn no_ca() -> Response {
    let message = texts::tr!("api.machines.noCa");
    ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "no_ca", message).into_response()
}

fn error(e: MachinesError) -> Response {
    match e {
        MachinesError::Invalid("role") => invalid("role", texts::tr!("api.machines.invalidRole")),
        MachinesError::Invalid("main_pool") => {
            invalid("pool", texts::tr!("api.machines.lakePoolMainCannotGrow"))
        }
        MachinesError::Invalid("nodes") => {
            invalid("nodes", texts::tr!("api.machines.lakePoolNodes"))
        }
        MachinesError::Invalid("node") => invalid("node", texts::tr!("api.machines.lakePoolNode")),
        MachinesError::Invalid("pool") => invalid("pool", texts::tr!("api.machines.lakePoolName")),
        MachinesError::Invalid(field) => invalid(field, texts::tr!("api.machines.invalid")),
        MachinesError::NotFound => {
            ApiError::not_found(texts::tr!("api.machines.notFound")).into_response()
        }
        MachinesError::NotAllowed(state) => ApiError::conflict(
            "transition_not_allowed",
            texts::tr!("api.machines.notAllowed", state = state.as_str()),
        )
        .into_response(),
        MachinesError::InLakePool => ApiError::conflict(
            "lake_pool_in_lake",
            texts::tr!("api.machines.lakePoolInLake"),
        )
        .into_response(),
        MachinesError::InLakeDrbd => ApiError::conflict(
            "lake_drbd_in_lake",
            texts::tr!("api.machines.lakeDrbdInLake"),
        )
        .into_response(),
        MachinesError::Unavailable => no_ca(),
        MachinesError::Backend(e) => ApiError::internal(format!("machines: {e}")).into_response(),
    }
}

pub(crate) fn epoch(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
