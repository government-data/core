//! The silver reads route (decision 0089's amendment, ruling of
//! 2026-12-01): `engine-trino`'s rules service reports, with its machine
//! token of the grants' audience, each person's query that read a
//! dataset's silver tables through Trino; the core records one
//! `silver_read` row per query and dataset in its chained audit (decision
//! 0070). No reason is asked. The report carries the query's id, the
//! person's Trino user, when it was created, the statement's SHA-256, how
//! many rows it answered and the silver columns it read: never the
//! statement nor a value. A report sent again adds nothing.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::SystemTime;

use async_trait::async_trait;
use axum::{
    extract::{rejection::JsonRejection, State},
    http::{header::AUTHORIZATION, HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use serde::Deserialize;

use crate::job_grants::is_name;
use crate::machine_tokens::MachineTokens;

/// The route.
pub const PATH: &str = "/internal/quality/v1/silver-reads";

/// At most this many datasets, and columns per dataset, in one report.
const MAX_READS: usize = 64;
const MAX_COLUMNS: usize = 1024;

/// One query's report, as the rules service sends it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    /// Trino's query id.
    pub query_id: String,
    /// The Trino user: `person-<account id>`.
    pub user: String,
    /// When Trino created the query, RFC 3339.
    pub created_at: String,
    /// The statement's SHA-256, lower-case hex.
    pub statement_digest: String,
    /// How many rows the query answered.
    pub rows: u64,
    /// The address Trino saw the query come from.
    #[serde(default)]
    pub client_address: Option<String>,
    /// The client's `source`, as Trino saw it.
    #[serde(default)]
    pub source: Option<String>,
    /// Each dataset whose silver it read, with the columns it read.
    pub reads: Vec<DatasetRead>,
}

/// A dataset's silver, as one query read it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatasetRead {
    pub dataset: String,
    pub columns: Vec<String>,
}

/// One row to record: a query's read of one dataset's silver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SilverRead {
    /// The person's account id.
    pub account: String,
    /// The machine client that reported it.
    pub reporter: String,
    pub dataset: String,
    pub query_id: String,
    pub statement_digest: String,
    pub rows: u32,
    pub columns: Vec<String>,
    /// The address Trino saw, or empty.
    pub ip: String,
    pub source: Option<String>,
    pub at: SystemTime,
}

/// Where the reads are recorded: the audit trail.
#[async_trait]
pub trait SilverReadLog: Send + Sync {
    /// Records `read`: `false` when that query's read of that dataset is
    /// already recorded.
    async fn record(&self, read: &SilverRead) -> Result<bool, String>;
}

#[derive(Clone)]
struct Api {
    tokens: Arc<dyn MachineTokens>,
    log: Arc<dyn SilverReadLog>,
}

/// `POST /internal/quality/v1/silver-reads`.
pub fn routes(tokens: Arc<dyn MachineTokens>, log: Arc<dyn SilverReadLog>) -> Router {
    Router::new()
        .route(PATH, post(report))
        .with_state(Api { tokens, log })
}

type Answer = (StatusCode, Json<serde_json::Value>);

fn answer(status: StatusCode, body: serde_json::Value) -> Answer {
    (status, Json(body))
}

async fn report(
    State(api): State<Api>,
    headers: HeaderMap,
    body: Result<Json<Report>, JsonRejection>,
) -> Answer {
    let caller = headers
        .get(AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .and_then(|t| api.tokens.client(t));
    let Some(caller) = caller else {
        return answer(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({"error": "unauthorized"}),
        );
    };
    let invalid = || {
        answer(
            StatusCode::BAD_REQUEST,
            serde_json::json!({"error": "invalid_report"}),
        )
    };
    let Ok(Json(report)) = body else {
        return invalid();
    };
    let Some(reads) = reads_of(&report, &caller.worker_prefix()) else {
        return invalid();
    };
    let (mut recorded, mut already) = (0u32, 0u32);
    for read in &reads {
        match api.log.record(read).await {
            Ok(true) => recorded += 1,
            Ok(false) => already += 1,
            Err(e) => {
                tracing::error!("silver reads: the audit: {e}");
                return answer(
                    StatusCode::SERVICE_UNAVAILABLE,
                    serde_json::json!({"error": "audit_unavailable"}),
                );
            }
        }
    }
    answer(
        StatusCode::OK,
        serde_json::json!({"recorded": recorded, "already": already}),
    )
}

/// The rows of a report, one per dataset, or `None` when anything in it
/// is not what the rules service sends.
pub fn reads_of(report: &Report, reporter: &str) -> Option<Vec<SilverRead>> {
    let query_ok = !report.query_id.is_empty()
        && report.query_id.len() <= 64
        && report
            .query_id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    let account = report
        .user
        .strip_prefix("person-")
        .filter(|id| is_uuid(id))?;
    let digest_ok = report.statement_digest.len() == 64
        && report
            .statement_digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    let at: SystemTime = chrono::DateTime::parse_from_rfc3339(&report.created_at)
        .ok()?
        .to_utc()
        .into();
    if !query_ok || !digest_ok || report.reads.is_empty() || report.reads.len() > MAX_READS {
        return None;
    }
    let mut datasets: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for r in &report.reads {
        let columns_ok = r.columns.len() <= MAX_COLUMNS && r.columns.iter().all(|c| is_column(c));
        if !is_name(&r.dataset) || !columns_ok {
            return None;
        }
        let columns = datasets.entry(&r.dataset).or_default();
        for c in &r.columns {
            if !columns.contains(c) {
                columns.push(c.clone());
            }
        }
    }
    let ip = report
        .client_address
        .as_deref()
        .and_then(|a| a.parse::<std::net::IpAddr>().ok())
        .map(|a| a.to_string())
        .unwrap_or_default();
    let source = report
        .source
        .as_deref()
        .filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
        .map(str::to_string);
    let rows = u32::try_from(report.rows).unwrap_or(u32::MAX);
    Some(
        datasets
            .into_iter()
            .map(|(dataset, columns)| SilverRead {
                account: account.to_string(),
                reporter: reporter.to_string(),
                dataset: dataset.to_string(),
                query_id: report.query_id.clone(),
                statement_digest: report.statement_digest.clone(),
                rows,
                columns,
                ip: ip.clone(),
                source: source.clone(),
                at,
            })
            .collect(),
    )
}

/// A lower-case uuid, as an account id is.
fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
        })
}

/// A column's name as Trino reports it: printable, at most 128 characters.
fn is_column(s: &str) -> bool {
    !s.is_empty() && s.chars().count() <= 128 && !s.chars().any(char::is_control)
}
