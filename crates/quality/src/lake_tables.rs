//! The lake listed as a source (decision 0043, point 1): the warehouse's
//! namespaces as schemas and each table with its columns, from the lake's
//! Iceberg catalog and the tables' metadata, never a row. The server lists
//! it itself through its catalog port (decision 0090, ruling 126: no job,
//! no engine); the installation keeps its last listing.
//! `GET /quality/lake/tables` gives it to whoever may view some rules;
//! `POST` lists again, behind `quality:ManageSources` on some source,
//! audited. A `lake_tables` job's report, from a worker that still runs
//! one queued before, is kept as before.

use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{extract::State, Extension, Json, Router};
use contracts::{AuditEntry, Caller, Change};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::OpenApi;
use uuid::Uuid;

use std::sync::Arc;

use crate::job_sources;
use crate::lake::{self, LakeAccess, TableCatalog};
use crate::refusal::refuse;
use crate::source_api::MANAGE;
use crate::source_tables::{assemble, Kept, ListingView, SourceColumn, SourceTable, MAX_TABLES};
use crate::tables_api::ListingQueued;
use crate::worker_api::WorkerApi;

/// The job's kind.
pub const KIND: &str = "lake_tables";
/// Who may read the lake's listing: whoever may view some rules.
const VIEW_RULES: &str = "quality:ViewRules";
/// The longest namespace, table or column name a listing takes.
const MAX_NAME: usize = 255;

/// What a `lake_tables` job reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LakeListing {
    pub tables: Vec<SourceTable>,
    /// More than [`MAX_TABLES`] were there.
    #[serde(default)]
    pub truncated: bool,
}

impl LakeListing {
    /// At most [`MAX_TABLES`], each named and its columns too.
    pub fn is_valid(&self) -> bool {
        let named = |s: &str| !s.is_empty() && s.chars().count() <= MAX_NAME;
        self.tables.len() <= MAX_TABLES
            && self.tables.iter().all(|t| {
                named(&t.schema)
                    && named(&t.name)
                    && t.columns
                        .iter()
                        .all(|c| named(&c.name) && !c.data_type.is_empty())
            })
    }
}

#[derive(Clone)]
struct Api {
    pool: PgPool,
    tables: Option<Arc<dyn TableCatalog>>,
}

/// `GET` and `POST /quality/lake/tables`; without the lake's catalog the
/// `POST` answers 503.
pub fn routes(pool: PgPool, tables: Option<Arc<dyn TableCatalog>>) -> Router {
    Router::new()
        .route("/quality/lake/tables", get(listing).post(refresh))
        .with_state(Api { pool, tables })
}

/// The routes' OpenAPI paths.
#[derive(Debug, OpenApi)]
#[openapi(paths(listing, refresh))]
pub struct LakeTablesDoc;

fn internal(e: &sqlx::Error) -> Response {
    tracing::error!("lake tables: {e}");
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

/// The lake's last listing.
pub async fn view(pool: &PgPool) -> Result<ListingView, sqlx::Error> {
    let kept: Option<Kept> =
        sqlx::query_as("SELECT job, listed_at, tables, truncated FROM quality.lake_tables")
            .fetch_optional(pool)
            .await?;
    Ok(assemble(None, kept))
}

/// Lists the lake from `catalog`: every namespace's tables by name, at
/// most [`MAX_TABLES`], each with its columns from its metadata.
pub async fn list(catalog: &dyn TableCatalog) -> Result<LakeListing, String> {
    let warehouse = lake::WAREHOUSE;
    let mut namespaces = catalog.namespaces(warehouse).await?;
    namespaces.sort();
    let mut named = Vec::new();
    let mut truncated = false;
    'all: for ns in namespaces {
        let mut tables = catalog.tables(warehouse, &ns).await?;
        tables.sort();
        for t in tables {
            if named.len() == MAX_TABLES {
                truncated = true;
                break 'all;
            }
            named.push((ns.clone(), t));
        }
    }
    let mut tables = Vec::with_capacity(named.len());
    for (ns, t) in named {
        // A table dropped since it was listed is left out.
        let Some(columns) = catalog.columns(warehouse, &ns, &t).await? else {
            continue;
        };
        let columns = columns
            .into_iter()
            .map(|(name, data_type)| SourceColumn {
                name,
                data_type,
                nullable: None,
            })
            .collect();
        tables.push(SourceTable {
            schema: ns,
            name: t,
            columns,
        });
    }
    Ok(LakeListing { tables, truncated })
}

/// Keeps a listing the server read as the lake's last.
async fn keep(pool: &PgPool, id: Uuid, listing: &LakeListing) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO quality.lake_tables (job, asked_at, tables, truncated)
         VALUES ($1, now(), $2, $3)
         ON CONFLICT (tenant_id) DO UPDATE
            SET job = EXCLUDED.job, asked_at = EXCLUDED.asked_at, listed_at = now(),
                tables = EXCLUDED.tables, truncated = EXCLUDED.truncated",
    )
    .bind(id)
    .bind(sqlx::types::Json(&listing.tables))
    .bind(listing.truncated)
    .execute(pool)
    .await
    .map(|_| ())
}

/// Keeps job `job`'s listing as the lake's last, unless a newer job's is.
pub(crate) async fn store(
    pool: &PgPool,
    job: Uuid,
    listing: &LakeListing,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO quality.lake_tables (job, asked_at, tables, truncated)
         SELECT j.id, j.created_at, $2, $3 FROM quality.jobs j WHERE j.id = $1
         ON CONFLICT (tenant_id) DO UPDATE
            SET job = EXCLUDED.job, asked_at = EXCLUDED.asked_at, listed_at = now(),
                tables = EXCLUDED.tables, truncated = EXCLUDED.truncated
          WHERE quality.lake_tables.asked_at <= EXCLUDED.asked_at",
    )
    .bind(job)
    .bind(sqlx::types::Json(&listing.tables))
    .bind(listing.truncated)
    .execute(pool)
    .await
    .map(|_| ())
}

/// A listing job's credentials, recorded first: the warehouse's metadata,
/// no data file; none without an issuer.
pub(crate) async fn access(
    api: &WorkerApi,
    job: Uuid,
    client: &str,
    headers: &HeaderMap,
) -> Result<Option<LakeAccess>, StatusCode> {
    let Some(issuer) = &api.services.lake else {
        return Ok(None);
    };
    let warehouse = lake::WAREHOUSE.to_string();
    job_sources::record(
        api.services.issues.as_deref(),
        job,
        KIND,
        client,
        headers,
        &format!("warehouse/{warehouse}/metadata"),
    )
    .await?;
    issuer
        .issue(
            &format!("job-{job}"),
            &lake::LakeGrant::metadata(&warehouse),
        )
        .await
        .map(Some)
        .map_err(|e| {
            tracing::error!("lake credentials: {e}");
            StatusCode::SERVICE_UNAVAILABLE
        })
}

/// A `lake_tables` job's report, kept if it holds together.
pub(crate) async fn report(
    pool: &PgPool,
    job: Uuid,
    body: serde_json::Value,
) -> Result<StatusCode, StatusCode> {
    let listing: LakeListing =
        serde_json::from_value(body).map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
    if !listing.is_valid() {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    store(pool, job, &listing).await.map_err(|e| {
        tracing::error!("lake tables report: {e}");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    Ok(StatusCode::NO_CONTENT)
}

/// The lake's last listing, names and columns only.
#[utoipa::path(get, path = "/quality/lake/tables", operation_id = "quality_lake_tables",
    tag = "sources",
    responses((status = 200, description = "Its last listing", body = ListingView),
        (status = 401), (status = 403, description = "May view no rules")))]
async fn listing(State(api): State<Api>, Extension(caller): Extension<Caller>) -> Response {
    if !caller.can_some(VIEW_RULES) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    match view(&api.pool).await {
        Ok(view) => Json(view).into_response(),
        Err(e) => internal(&e),
    }
}

/// Lists the lake again, from its catalog; answers once it is kept.
#[utoipa::path(post, path = "/quality/lake/tables", operation_id = "quality_list_lake_tables",
    tag = "sources",
    responses((status = 202, description = "Listed and kept; `job` names the listing", body = ListingQueued),
        (status = 401), (status = 403, description = "May manage no source"),
        (status = 503, description = "No lake catalog here, or it did not answer")))]
async fn refresh(State(api): State<Api>, Extension(caller): Extension<Caller>) -> Response {
    if !caller.can_some(MANAGE) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let Some(catalog) = api.tables.clone() else {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "lake_not_configured");
    };
    let listing = match list(catalog.as_ref()).await {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!("lake tables: listing: {e}");
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "lake_unavailable");
        }
    };
    let job = Uuid::new_v4();
    if let Err(e) = keep(&api.pool, job, &listing).await {
        return internal(&e);
    }
    let entry = AuditEntry {
        action: MANAGE,
        resource: "lake".into(),
        change: Change::Ran,
    };
    if let Err(e) = caller.audit(entry).await {
        tracing::error!("lake tables: audit: {e}");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    (StatusCode::ACCEPTED, Json(ListingQueued { job })).into_response()
}
