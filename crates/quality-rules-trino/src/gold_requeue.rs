//! An `slas` job's rewrite of the remediation queues chart (decision 0089,
//! point 2.2 and the ruling of 2026-12-03): for each of the dataset's cuts
//! whose current run has rows in `chart_remediation_queues`, the same rows
//! computed again with the SLAs the job wrote, as `slas_seq` the job's
//! `run_seq`; then the lower `slas_seq` rows of those runs go.
//! `v_chart_remediation_queues` reads the highest, so a reader sees the
//! old rows or the new ones whole. Only `overdue` and `sla_days` change:
//! which queues a dimension keeps depends on the findings alone.

use quality_rules_sql::quote_text;

use crate::gold::GOLD;
use crate::gold_charts_groups::{queues, Queues};
use crate::{Error, Statement};

const TABLE: &str = "chart_remediation_queues";

fn plain(sql: String) -> Statement {
    Statement { sql }
}

/// The new rows of every current run of the dataset's cuts in the chart,
/// with the dataset's SLAs of run `slas_run` (the job's own, just
/// written), as `slas_seq` `seq`.
pub fn requeue(dataset: &str, slas_run: &str, seq: i64) -> Result<Statement, Error> {
    let d = quote_text(dataset)?;
    let body = queues(&Queues {
        slas: format!("dataset = {d} AND run_id = {}", quote_text(slas_run)?),
        with: format!(
            "latest AS (SELECT cut, max_by(run_id, run_seq) AS run_id \
             FROM {GOLD}.\"run_summary\" WHERE dataset = {d} GROUP BY cut), \
             cur AS (SELECT DISTINCT c.cut, c.run_id FROM {GOLD}.\"{TABLE}\" c \
             JOIN latest l ON c.cut = l.cut AND c.run_id = l.run_id WHERE c.dataset = {d}), "
        ),
        from: " JOIN cur ON f.cut = cur.cut AND f.run_id = cur.run_id".into(),
        scope: format!("f.dataset = {d}"),
        cut: "f.cut".into(),
        keys: &["cut", "run_id"],
        seq,
    });
    let cols: Vec<String> = crate::gold_chart_tables::REMEDIATION_QUEUES
        .columns
        .iter()
        .map(|(n, _)| format!("\"{n}\""))
        .collect();
    Ok(plain(format!(
        "INSERT INTO {GOLD}.\"{TABLE}\" (dataset, cut, run_id, {}) SELECT {d}, b.* FROM ({body}) b",
        cols.join(", ")
    )))
}

fn of_seq(dataset: &str, seq: i64) -> Result<String, Error> {
    Ok(format!(
        "{GOLD}.\"{TABLE}\" WHERE dataset = {} AND slas_seq = {seq}",
        quote_text(dataset)?
    ))
}

/// What an earlier attempt of the job wrote (a retry keeps its bundle and
/// so its `seq`), counted before its delete.
pub fn requeued_rows(dataset: &str, seq: i64) -> Result<Statement, Error> {
    Ok(plain(format!(
        "SELECT count(*) FROM {}",
        of_seq(dataset, seq)?
    )))
}

/// An earlier attempt's rows go, before the insert.
pub fn delete_requeued(dataset: &str, seq: i64) -> Result<Statement, Error> {
    Ok(plain(format!("DELETE FROM {}", of_seq(dataset, seq)?)))
}

/// The rows the job's replace: of the runs it wrote rows for, those of a
/// lower `slas_seq` (an evaluate's rows from before the column count as
/// lower). A run that became current since, which it did not write, is
/// left whole.
fn superseded(dataset: &str, seq: i64) -> Result<String, Error> {
    let d = quote_text(dataset)?;
    Ok(format!(
        "{GOLD}.\"{TABLE}\" WHERE dataset = {d} AND coalesce(slas_seq, -1) < {seq} \
         AND (cut, run_id) IN (SELECT cut, run_id FROM {GOLD}.\"{TABLE}\" \
         WHERE dataset = {d} AND slas_seq = {seq})"
    ))
}

/// The replaced rows, counted before their delete.
pub fn superseded_queues(dataset: &str, seq: i64) -> Result<Statement, Error> {
    Ok(plain(format!(
        "SELECT count(*) FROM {}",
        superseded(dataset, seq)?
    )))
}

/// The replaced rows go, after the insert.
pub fn delete_superseded_queues(dataset: &str, seq: i64) -> Result<Statement, Error> {
    Ok(plain(format!("DELETE FROM {}", superseded(dataset, seq)?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rewrite_reads_the_current_runs_in_the_chart_with_the_jobs_slas() {
        let sql = requeue("loans", "j-1", 42).unwrap().sql;
        assert!(sql.starts_with(&format!(
            "INSERT INTO {GOLD}.\"chart_remediation_queues\" (dataset, cut, run_id, \
             \"dimension\", \"grp\", \"open\", \"overdue\", \"resolved\", \"oldest_days\", \
             \"sla_days\", \"priority\", \"slas_seq\") SELECT 'loans', b.* FROM (WITH latest AS"
        )));
        assert!(sql.contains("WHERE dataset = 'loans' AND run_id = 'j-1' GROUP BY dimension, grp"));
        assert!(sql.contains("JOIN cur ON f.cut = cur.cut AND f.run_id = cur.run_id"));
        assert!(sql.contains("date_diff('day', f.since, f.cut)"));
        assert!(sql.contains("GROUP BY f.cut, f.run_id, f.dimension, f.grp"));
        assert!(sql.contains("SELECT cut, run_id, dimension, grp, open, overdue"));
        assert!(sql.contains("BIGINT '42' FROM"));
        assert!(sql.contains("PARTITION BY cut, run_id, dimension ORDER BY open DESC, grp"));
    }

    #[test]
    fn only_the_runs_written_lose_their_lower_rows() {
        let count = superseded_queues("loans", 42).unwrap().sql;
        let delete = delete_superseded_queues("loans", 42).unwrap().sql;
        assert!(count.starts_with("SELECT count(*) FROM"));
        assert_eq!(
            delete.strip_prefix("DELETE FROM"),
            count.strip_prefix("SELECT count(*) FROM")
        );
        assert!(delete.contains("coalesce(slas_seq, -1) < 42"));
        assert!(delete.ends_with("WHERE dataset = 'loans' AND slas_seq = 42)"));
        assert!(delete_requeued("loans", 42)
            .unwrap()
            .sql
            .ends_with("WHERE dataset = 'loans' AND slas_seq = 42"));
        assert!(requeued_rows("loans", 42)
            .unwrap()
            .sql
            .starts_with("SELECT count(*)"));
    }
}
