//! The health figures as the API's metrics (decision 0092, point 6): the
//! queue by kind and state, the runs finished by kind and result, and the
//! lake's last maintenance by scope. Counts, seconds and instants only: no
//! dataset, cut, run or job leaves here, and every label comes from a
//! fixed list.

use std::sync::atomic::AtomicU64;
use std::sync::LazyLock;

use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use prometheus_client::metrics::gauge::Gauge;
use prometheus_client::registry::Registry;
use sqlx::PgPool;

use crate::queue_ready::KINDS;

/// The states of a queued job a `state` label takes.
pub const STATES: [&str; 4] = ["ready", "waiting", "running", "lease_expired"];

/// The kinds a run's bundle may carry besides the queue's ([`KINDS`]); any
/// other is `other`.
const RUN_KINDS: [&str; 8] = [
    "prepare",
    "derive",
    "domains",
    "directory",
    "backfill",
    "rule_test",
    "retract",
    "slas",
];

/// The `kind` label of a run's or job's kind: itself if fixed, else `other`.
pub fn kind_label(kind: &str) -> &'static str {
    KINDS
        .iter()
        .chain(RUN_KINDS.iter())
        .find(|k| **k == kind)
        .copied()
        .unwrap_or("other")
}

type Labels2 = [(&'static str, &'static str); 2];
type Labels1 = [(&'static str, &'static str); 1];

/// `qd_runs_finished_total{kind, result}`: one per process, as the file;
/// the report route counts into it ([`run_finished`]) and
/// [`HealthGauges::register`] registers it.
static RUNS_FINISHED: LazyLock<Family<Labels2, Counter>> = LazyLock::new(Family::default);

/// A run's report was kept: its kind and whether it is `done`.
pub fn run_finished(kind: &str, done: bool) {
    let result = if done { "done" } else { "failed" };
    RUNS_FINISHED
        .get_or_create(&[("kind", kind_label(kind)), ("result", result)])
        .inc();
}

/// The queued and running jobs of one kind, as Health's table.
#[derive(Debug, Clone, Default, PartialEq, Eq, sqlx::FromRow)]
pub struct QueueRow {
    pub kind: String,
    pub ready: i64,
    pub waiting: i64,
    pub running: i64,
    pub lease_expired: i64,
}

/// The queue now, by kind: ready to take, waiting for their backoff,
/// running with a live lease, and running with a lease run out.
pub async fn queue(pool: &PgPool) -> Result<Vec<QueueRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT kind,
                count(*) FILTER (WHERE state = 'queued' AND not_before <= now()) AS ready,
                count(*) FILTER (WHERE state = 'queued' AND not_before > now()) AS waiting,
                count(*) FILTER (WHERE state = 'running' AND lease_until > now()) AS running,
                count(*) FILTER (WHERE state = 'running' AND lease_until <= now()) AS lease_expired
           FROM quality.jobs
          WHERE state IN ('queued', 'running')
          GROUP BY kind",
    )
    .fetch_all(pool)
    .await
}

/// The lake's maintenance of one scope, in seconds since the epoch (0 for
/// none).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Maintenance {
    /// Gold: its last done. Datasets: the oldest of each maintained
    /// dataset's last done.
    pub last_done: f64,
    /// The last that failed.
    pub last_failed: f64,
}

/// Gold's maintenance and the datasets', from the runs' reports (a run the
/// orchestrator fires has no `quality.jobs` row).
pub async fn maintenance(pool: &PgPool) -> Result<(Maintenance, Maintenance), sqlx::Error> {
    let rows: Vec<(bool, Option<f64>, Option<f64>)> = sqlx::query_as(
        "WITH last AS (
             SELECT b.dataset,
                    max(r.received_at) FILTER (WHERE r.state = 'done') AS done,
                    max(r.received_at) FILTER (WHERE r.state = 'failed') AS failed
               FROM quality.job_bundles b JOIN quality.job_reports r ON r.run = b.run
              WHERE b.kind = 'maintain'
              GROUP BY b.dataset)
         SELECT gold,
                extract(epoch FROM CASE WHEN gold THEN max(done) ELSE min(done) END)::float8,
                extract(epoch FROM max(failed))::float8
           FROM (SELECT dataset IS NULL AS gold, done, failed FROM last) s
          GROUP BY gold",
    )
    .fetch_all(pool)
    .await?;
    let mut gold = Maintenance::default();
    let mut datasets = Maintenance::default();
    for (is_gold, done, failed) in rows {
        let m = if is_gold { &mut gold } else { &mut datasets };
        m.last_done = done.unwrap_or_default();
        m.last_failed = failed.unwrap_or_default();
    }
    Ok((gold, datasets))
}

type Instant = Family<Labels1, Gauge<f64, AtomicU64>>;

/// `qd_queue_jobs`, the maintenance's two instants, and the runs finished.
#[derive(Debug, Clone, Default)]
pub struct HealthGauges {
    queue: Family<Labels2, Gauge>,
    last_done: Instant,
    last_failed: Instant,
}

impl HealthGauges {
    /// The gauges and [`run_finished`]'s counter, registered in the API's
    /// `registry`.
    pub fn register(registry: &mut Registry) -> Self {
        let gauges = Self::default();
        registry.register(
            "qd_queue_jobs",
            "Jobs queued or running now, by kind and state.",
            gauges.queue.clone(),
        );
        registry.register(
            "qd_runs_finished",
            "Runs whose report was kept, by kind and result.",
            RUNS_FINISHED.clone(),
        );
        registry.register(
            "qd_lake_maintenance_last_done_timestamp_seconds",
            "The lake's last maintenance done: gold's, and the oldest of the datasets'.",
            gauges.last_done.clone(),
        );
        registry.register(
            "qd_lake_maintenance_last_failed_timestamp_seconds",
            "The lake's last maintenance that failed, by scope.",
            gauges.last_failed.clone(),
        );
        gauges
    }

    /// Every kind of [`KINDS`] (every kind the queue allows) in every state
    /// of [`STATES`], 0 when none; a kind outside it never becomes a label.
    pub fn set_queue(&self, rows: &[QueueRow]) {
        let mut by: Vec<(&str, [i64; 4])> = KINDS.iter().map(|k| (*k, [0; 4])).collect();
        for row in rows {
            if let Some((_, n)) = by.iter_mut().find(|(k, _)| *k == row.kind) {
                for (i, v) in [row.ready, row.waiting, row.running, row.lease_expired]
                    .into_iter()
                    .enumerate()
                {
                    n[i] += v;
                }
            }
        }
        for (kind, n) in by {
            for (state, v) in STATES.into_iter().zip(n) {
                self.queue
                    .get_or_create(&[("kind", kind), ("state", state)])
                    .set(v);
            }
        }
    }

    /// Gold's and the datasets' maintenance.
    pub fn set_maintenance(&self, gold: Maintenance, datasets: Maintenance) {
        for (scope, m) in [("gold", gold), ("datasets", datasets)] {
            self.last_done
                .get_or_create(&[("scope", scope)])
                .set(m.last_done);
            self.last_failed
                .get_or_create(&[("scope", scope)])
                .set(m.last_failed);
        }
    }
}

#[cfg(test)]
#[path = "health_metrics_tests.rs"]
mod tests;
