//! What a `maintain` job's bundle needs from PostgreSQL (decision 0090,
//! point 6.5; rulings 123 to 125). Names and dates only.
//!
//! - The cuts accepted since the last `maintain` of the same scope (a
//!   dataset, or gold for none) that finished: a cut that is `done` and
//!   whose evaluation reported `done` after it; every `done` cut before a
//!   first one. The newest [`MAX_CUTS`] at most.
//! - For a dataset, each of those cuts' superseded loads: its extraction
//!   jobs and runs other than its accepted load (its last extraction run
//!   reported done, else `quality.cuts.extract_job`).
//! - For a dataset, the runs that may have left scratch rows (evaluations
//!   and rule tests) more than a day old, since a day before the last one.
//!
//! A finished run is in `quality.job_reports`, its kind and scope in
//! `quality.job_bundles`: a run the orchestrator fires has no
//! `quality.jobs` row of its own.

use chrono::NaiveDate;
use sqlx::PgPool;

use crate::job_inputs::FactsError;

/// The most cuts one `maintain` takes, the newest first.
pub const MAX_CUTS: i64 = 100;
/// The most runs whose scratch rows one `maintain` clears.
pub const MAX_SCRATCH_RUNS: i64 = 200;

/// A `maintain`'s inputs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MaintainFacts {
    /// `(dataset, cut)`, oldest first; a cut as `YYYY-MM-DD`.
    pub cuts: Vec<(String, String)>,
    /// `(cut, load)` superseded, for a dataset's maintenance only.
    pub superseded: Vec<(String, String)>,
    /// Runs whose scratch rows may be left, for a dataset's only.
    pub scratch_runs: Vec<String>,
}

fn failed(e: sqlx::Error) -> FactsError {
    FactsError::Failed(e.to_string())
}

/// The facts of a `maintain` of `dataset`, or of gold for `None`.
pub async fn facts(pool: &PgPool, dataset: Option<&str>) -> Result<MaintainFacts, FactsError> {
    let since: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "SELECT max(r.received_at) FROM quality.job_reports r
           JOIN quality.job_bundles b ON b.run = r.run
          WHERE b.kind = 'maintain' AND r.state = 'done'
            AND b.dataset IS NOT DISTINCT FROM $1",
    )
    .bind(dataset)
    .fetch_one(pool)
    .await
    .map_err(failed)?;
    let mut cuts: Vec<(String, NaiveDate)> = sqlx::query_as(
        "SELECT c.dataset, c.cut FROM quality.cuts c
          WHERE c.state = 'done' AND ($1::text IS NULL OR c.dataset = $1)
            AND ($2::timestamptz IS NULL OR EXISTS (
                SELECT 1 FROM quality.job_bundles b
                  JOIN quality.job_reports r ON r.run = b.run
                 WHERE b.kind IN ('evaluate', 'backfill') AND r.state = 'done'
                   AND b.dataset = c.dataset AND b.cut = c.cut AND r.received_at > $2))
          ORDER BY c.cut DESC, c.dataset LIMIT $3",
    )
    .bind(dataset)
    .bind(since)
    .bind(MAX_CUTS)
    .fetch_all(pool)
    .await
    .map_err(failed)?;
    cuts.reverse();
    let dates: Vec<NaiveDate> = cuts.iter().map(|(_, c)| *c).collect();
    let cuts = cuts.into_iter().map(|(d, c)| (d, c.to_string())).collect();
    let Some(dataset) = dataset else {
        return Ok(MaintainFacts {
            cuts,
            ..MaintainFacts::default()
        });
    };
    let sql = format!(
        "SELECT DISTINCT l.cut, l.load FROM quality.cuts c
           JOIN LATERAL (
               SELECT b.cut, b.run AS load FROM quality.job_bundles b
                WHERE b.kind = 'extract' AND b.dataset = c.dataset AND b.cut = c.cut
               UNION
               SELECT c.cut, j.id::text FROM quality.jobs j
                WHERE j.kind = 'extract' AND j.dataset = c.dataset
                  AND j.parameters->>'cut_id' = c.id::text) l ON true
          WHERE c.dataset = $1 AND c.cut = ANY($2)
            AND l.load IS DISTINCT FROM {}
          ORDER BY l.cut, l.load",
        crate::job_inputs::ACCEPTED_LOAD
    );
    let superseded: Vec<(NaiveDate, String)> = sqlx::query_as(&sql)
        .bind(dataset)
        .bind(&dates)
        .fetch_all(pool)
        .await
        .map_err(failed)?;
    let scratch_runs = sqlx::query_scalar(
        "SELECT b.run FROM quality.job_bundles b
          WHERE b.dataset = $1 AND b.kind IN ('evaluate', 'backfill', 'rule_test')
            AND b.created_at < now() - interval '1 day'
            AND ($2::timestamptz IS NULL OR b.created_at > $2 - interval '1 day')
          ORDER BY b.created_at LIMIT $3",
    )
    .bind(dataset)
    .bind(since)
    .bind(MAX_SCRATCH_RUNS)
    .fetch_all(pool)
    .await
    .map_err(failed)?;
    Ok(MaintainFacts {
        cuts,
        superseded: superseded
            .into_iter()
            .map(|(c, l)| (c.to_string(), l))
            .collect(),
        scratch_runs,
    })
}
