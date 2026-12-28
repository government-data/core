//! Settings → Lake, the data buckets (quality decision 0114, amendment of
//! 2026-12-22), for whoever may do `admin:ManageMachines`: every bucket of
//! the lake, which are data buckets (a files source's location may be one),
//! each one's lifecycle read-only and who reads it. The rules are
//! [`MachinesService`]'s; here HTTP is only translated.
//!
//! | Route                               | Does                                          |
//! | ----------------------------------- | --------------------------------------------- |
//! | `GET /lake/data-buckets`            | every bucket, its mark, lifecycle and readers  |
//! | `POST /lake/data-buckets`           | `{bucket, create}`: marked (made first if asked) |
//! | `DELETE /lake/data-buckets/{bucket}` | unmarked, unless a module reads it or it holds tables |
//! | `POST /lake/data-buckets/{bucket}/layers` | marked for layers (quality decision 0114, layers per bucket) |

use application::{DataBucketError, DataBucketView, MachinesService};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use domain::AdminId;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::{epoch, origin};
use crate::auth::ClientIp;
use crate::error::ApiError;
use crate::session::CurrentSession;

/// The lake's buckets.
#[derive(Debug, Serialize, ToSchema)]
pub struct DataBucketsOut {
    buckets: Vec<DataBucketOut>,
    /// Why the lake's own list is missing (not reached); absent when it
    /// answered.
    lake_error: Option<String>,
}

/// One bucket.
#[derive(Debug, Serialize, ToSchema)]
pub struct DataBucketOut {
    bucket: String,
    /// One of the platform's own (`qd-lake`, `qd-…`): never a data bucket.
    internal: bool,
    /// Whether the lake has it.
    in_lake: bool,
    /// Whether it is a data bucket, who marked it and when (Unix seconds).
    data: bool,
    marked_by: Option<String>,
    marked_at: Option<i64>,
    /// What reads it: each module's holder and prefix (on a bucket not
    /// marked: what asks for it).
    readers: Vec<DataReaderOut>,
    /// Not a data bucket, and a module asks for it (a source declared by a
    /// configuration release, or saved before it was marked): marking it
    /// lets them read.
    pending: bool,
    /// A data bucket's lifecycle rules as the lake has them (edited in
    /// the lake's console); absent when not read.
    lifecycle: Option<Vec<LifecycleRuleOut>>,
    /// Holds layers: datasets' tables may live in it, each read and
    /// written with its own query-engine key; who marked it and when.
    /// `qd-lake`, the platform's own, always (marked by nobody).
    layers: bool,
    /// A layers bucket's Trino catalogs, named after it (`lake_<b>`,
    /// `lake_maint_<b>`, `gold_<b>`; `qd-lake`'s `lake_qd_lake`…); empty for
    /// any other bucket.
    catalogs: Vec<String>,
    layers_by: Option<String>,
    layers_at: Option<i64>,
}

/// A module reading a data bucket.
#[derive(Debug, Serialize, ToSchema)]
pub struct DataReaderOut {
    module: String,
    /// The module's own name for it (quality: `source/<name>`).
    holder: String,
    /// The prefix it reads (empty: the whole bucket).
    prefix: String,
}

/// One lifecycle rule.
#[derive(Debug, Serialize, ToSchema)]
pub struct LifecycleRuleOut {
    id: Option<String>,
    prefix: String,
    enabled: bool,
    /// Objects expire this many days after they were written.
    expire_days: Option<u32>,
    /// Earlier versions expire this many days after they were replaced.
    noncurrent_days: Option<u32>,
    /// Objects expire on this date.
    expire_date: Option<String>,
    /// Objects move to another storage class after this many days.
    transition_days: Option<u32>,
}

impl From<DataBucketView> for DataBucketOut {
    fn from(v: DataBucketView) -> Self {
        let layers = v.layers.is_some() || v.bucket == application::lake::WAREHOUSE;
        let catalogs = if layers {
            auth_gateway::layer_catalogs(&v.bucket).to_vec()
        } else {
            Vec::new()
        };
        Self {
            bucket: v.bucket,
            internal: v.internal,
            in_lake: v.in_lake,
            data: v.marked.is_some(),
            pending: v.pending,
            marked_by: v.marked.as_ref().map(|m| m.marked_by.clone()),
            marked_at: v.marked.as_ref().map(|m| epoch(m.marked_at)),
            layers,
            catalogs,
            layers_by: v.layers.as_ref().map(|l| l.by.clone()),
            layers_at: v.layers.as_ref().map(|l| epoch(l.at)),
            readers: v
                .claims
                .into_iter()
                .map(|c| DataReaderOut {
                    module: c.module,
                    holder: c.holder,
                    prefix: c.prefix,
                })
                .collect(),
            lifecycle: v.lifecycle.map(|rules| {
                rules
                    .into_iter()
                    .map(|r| LifecycleRuleOut {
                        id: r.id,
                        prefix: r.prefix,
                        enabled: r.enabled,
                        expire_days: r.expire_days,
                        noncurrent_days: r.noncurrent_days,
                        expire_date: r.expire_date,
                        transition_days: r.transition_days,
                    })
                    .collect()
            }),
        }
    }
}

/// A bucket to mark.
#[derive(Debug, Deserialize, ToSchema)]
pub struct MarkDataBucket {
    bucket: String,
    /// Make it in the lake first when it is not there.
    #[serde(default)]
    create: bool,
}

/// `GET /lake/data-buckets`: every bucket of the lake and the data buckets.
#[utoipa::path(
    get,
    path = "/lake/data-buckets",
    responses(
        (status = 200, description = "The lake's buckets", body = DataBucketsOut),
        (status = 401, description = "No valid session"),
        (status = 403, description = "Without admin:ManageMachines"),
        (status = 503, description = "No lake adapter here"),
    ),
    tag = "machines",
)]
pub async fn data_buckets_handler(State(machines): State<MachinesService>) -> Response {
    match machines.lake_data_buckets().await {
        Ok(view) => Json(DataBucketsOut {
            buckets: view.buckets.into_iter().map(DataBucketOut::from).collect(),
            lake_error: view.lake_error,
        })
        .into_response(),
        Err(e) => error(e),
    }
}

/// `POST /lake/data-buckets`: the bucket marked as a data bucket, made in
/// the lake first with `create`; audited.
#[utoipa::path(
    post,
    path = "/lake/data-buckets",
    request_body = MarkDataBucket,
    responses(
        (status = 201, description = "Marked"),
        (status = 204, description = "It was marked already"),
        (status = 404, description = "`lake_data_bucket_not_in_lake`: no such bucket and `create` not asked"),
        (status = 409, description = "`lake_refused`: the lake refused making it"),
        (status = 422, description = "`lake_data_bucket_not_allowed`: not a bucket's name, or an internal bucket"),
        (status = 502, description = "The lake did not answer"),
    ),
    tag = "machines",
)]
pub async fn mark_data_bucket_handler(
    State(machines): State<MachinesService>,
    Extension(session): Extension<CurrentSession>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(body): Json<MarkDataBucket>,
) -> Response {
    let (by, from) = (AdminId::new(&session.admin_id), origin(ip, &headers));
    match machines
        .mark_data_bucket(&body.bucket, body.create, &by, &from)
        .await
    {
        Ok(true) => StatusCode::CREATED.into_response(),
        Ok(false) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => error(e),
    }
}

/// `DELETE /lake/data-buckets/{bucket}`: the bucket is a data bucket no
/// more (its objects stay); refused while a module reads it; audited.
#[utoipa::path(
    delete,
    path = "/lake/data-buckets/{bucket}",
    params(("bucket" = String, Path, description = "The bucket's name")),
    responses(
        (status = 204, description = "Unmarked"),
        (status = 404, description = "`lake_data_bucket_not_marked`"),
        (status = 409, description = "`lake_data_bucket_in_use`: modules read it (named in the message); `lake_data_bucket_has_tables`: a layers bucket holding tables (its namespaces named)"),
        (status = 502, description = "The lake did not answer (asked whether a layers bucket holds tables)"),
    ),
    tag = "machines",
)]
pub async fn unmark_data_bucket_handler(
    State(machines): State<MachinesService>,
    Extension(session): Extension<CurrentSession>,
    Path(bucket): Path<String>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
) -> Response {
    let (by, from) = (AdminId::new(&session.admin_id), origin(ip, &headers));
    match machines.unmark_data_bucket(&bucket, &by, &from).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => error(e),
    }
}

/// `POST /lake/data-buckets/{bucket}/layers`: the data bucket marked for
/// layers (quality decision 0114, layers per bucket): its query-engine key
/// made, the lake told (table bucket, versioning, the engine's user);
/// audited. Asked again, the lake is told again.
#[utoipa::path(
    post,
    path = "/lake/data-buckets/{bucket}/layers",
    params(("bucket" = String, Path, description = "The bucket's name")),
    responses(
        (status = 201, description = "Marked for layers"),
        (status = 204, description = "It was marked already (the lake told again)"),
        (status = 404, description = "`lake_data_bucket_not_marked`: not a data bucket"),
        (status = 409, description = "`lake_layers_lifecycle`: its lifecycle expires or moves current objects (the rules named)"),
        (status = 422, description = "`lake_layers_not_allowed`: `maint` and `maint-…` hold no layers"),
        (status = 502, description = "The lake did not answer"),
    ),
    tag = "machines",
)]
pub async fn mark_layers_handler(
    State(machines): State<MachinesService>,
    Extension(session): Extension<CurrentSession>,
    Path(bucket): Path<String>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
) -> Response {
    let (by, from) = (AdminId::new(&session.admin_id), origin(ip, &headers));
    match machines.mark_layers_bucket(&bucket, &by, &from).await {
        Ok(true) => StatusCode::CREATED.into_response(),
        Ok(false) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => error(e),
    }
}

fn error(e: DataBucketError) -> Response {
    match e {
        DataBucketError::NotAllowed => ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "lake_data_bucket_not_allowed",
            texts::tr!("api.machines.dataBucketNotAllowed"),
        )
        .into_response(),
        DataBucketError::NotInLake => ApiError::new(
            StatusCode::NOT_FOUND,
            "lake_data_bucket_not_in_lake",
            texts::tr!("api.machines.dataBucketNotInLake"),
        )
        .into_response(),
        DataBucketError::NotMarked => ApiError::new(
            StatusCode::NOT_FOUND,
            "lake_data_bucket_not_marked",
            texts::tr!("api.machines.dataBucketNotMarked"),
        )
        .into_response(),
        DataBucketError::InUse(claims) => {
            let holders = claims
                .iter()
                .map(|c| format!("{} {}", c.module, c.holder))
                .collect::<Vec<_>>()
                .join(", ");
            ApiError::conflict(
                "lake_data_bucket_in_use",
                texts::tr!("api.machines.dataBucketInUse", holders = holders),
            )
            .into_response()
        }
        DataBucketError::LayersNotAllowed => ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "lake_layers_not_allowed",
            texts::tr!("api.machines.layersNotAllowed"),
        )
        .into_response(),
        DataBucketError::LayersLifecycle(rules) => ApiError::conflict(
            "lake_layers_lifecycle",
            texts::tr!("api.machines.layersLifecycle", rules = rules.join(", ")),
        )
        .into_response(),
        DataBucketError::HasTables(namespaces) => ApiError::conflict(
            "lake_data_bucket_has_tables",
            texts::tr!(
                "api.machines.dataBucketHasTables",
                namespaces = namespaces.join(", ")
            ),
        )
        .into_response(),
        DataBucketError::Lake(e) if e.retryable() => ApiError::bad_gateway(
            "lake_unreachable",
            texts::tr!(
                "api.machines.lakePoolLakeUnreachable",
                detail = e.to_string()
            ),
        )
        .into_response(),
        DataBucketError::Lake(e) => ApiError::conflict(
            "lake_refused",
            texts::tr!("api.machines.lakePoolLakeRefused", detail = e.to_string()),
        )
        .into_response(),
        DataBucketError::Unavailable => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "no_lake_admin",
            texts::tr!("api.machines.lakeAdminUnavailable"),
        )
        .into_response(),
        DataBucketError::Backend(e) => {
            ApiError::internal(format!("data buckets: {e}")).into_response()
        }
    }
}
