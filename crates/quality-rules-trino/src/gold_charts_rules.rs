//! The rule charts' rows (decision 0090, point 3.3; decision 0089, point
//! 2.1): `conformity_by_rule`, `trend_by_cut`, `failures_by_dimension`,
//! `failures_by_field` and `lowest_icd`, ported from the PostgreSQL forms
//! the core's chart routes ran until decision 0103, over the run's gold
//! rows and earlier cuts' current runs, written before the flip. Shares
//! and the IGCD are rounded to four decimals as those forms did (half away
//! from zero, in decimal arithmetic), so both gave the same rows.

use quality_rules_compile::Compiled;
use quality_rules_sql::quote_text;

use crate::gold::GOLD;
use crate::gold_charts::{this_run, this_run_of, TREND_CUTS};
use crate::gold_summary::{summary, Summary};
use crate::gold_write::Run;
use crate::{Error, Statement};

/// `expr` rounded to four decimals in decimal arithmetic, as a double.
fn rounded(expr: &str) -> String {
    format!("CAST(round(CAST({expr} AS DECIMAL(38, 18)), 4) AS DOUBLE)")
}

/// `1 − failures / applies`, rounded; NULL when nothing applied.
fn conformity(failures: &str, applies: &str) -> String {
    format!(
        "CASE WHEN {applies} > 0 THEN CAST(round(1 - CAST({failures} AS DECIMAL(38, 18)) \
         / {applies}, 4) AS DOUBLE) END"
    )
}

/// `chart_conformity_by_rule`'s rows: each rule of the run with its
/// counts, its conformity (guide, section 3) and its text, the `alert` of
/// `rules` (the run's compiled rules), none for a rule without one.
pub fn conformity_by_rule(run: &Run<'_>, rules: &[Compiled]) -> Result<Statement, Error> {
    let texts = rules
        .iter()
        .filter_map(|r| r.alert.as_ref().map(|a| (r.id.as_str(), a.as_str())))
        .map(|(id, a)| Ok(format!("({}, {})", quote_text(id)?, quote_text(a)?)))
        .collect::<Result<Vec<_>, Error>>()?;
    let (text, join) = if texts.is_empty() {
        ("CAST(NULL AS VARCHAR)".to_string(), String::new())
    } else {
        (
            "a.text".to_string(),
            format!(
                " LEFT JOIN (VALUES {}) AS a (id, text) ON a.id = r.rule",
                texts.join(", ")
            ),
        )
    };
    Ok(Statement {
        sql: format!(
            "SELECT r.rule, r.field, r.dimension, r.severity, r.applies, r.failures, {}, {text} \
             FROM {GOLD}.\"rule_results\" r{join} WHERE {}",
            conformity("r.failures", "r.applies"),
            this_run_of(run, "r.")?
        ),
    })
}

/// `chart_failures_by_dimension`'s rows: the run's rules by dimension and
/// severity, how many, where they applied and their failures (section 5).
pub fn failures_by_dimension(run: &Run<'_>) -> Result<Statement, Error> {
    Ok(Statement {
        sql: format!(
            "SELECT dimension, severity, count(*), sum(applies), sum(failures) \
             FROM {GOLD}.\"rule_results\" WHERE {} GROUP BY dimension, severity",
            this_run(run)?
        ),
    })
}

/// `chart_failures_by_field`'s rows: the run's rules by the field they
/// check (section 6).
pub fn failures_by_field(run: &Run<'_>) -> Result<Statement, Error> {
    Ok(Statement {
        sql: format!(
            "SELECT field, count(*), sum(applies), sum(failures) \
             FROM {GOLD}.\"rule_results\" WHERE {} GROUP BY field",
            this_run(run)?
        ),
    })
}

/// `chart_lowest_icd`'s rows: each field's mean ICD over the records where
/// it has one, the fields with none left out (section 7).
pub fn lowest_icd(run: &Run<'_>) -> Result<Statement, Error> {
    Ok(Statement {
        sql: format!(
            "SELECT field, {} FROM {GOLD}.\"field_quality\" WHERE {} AND mean_icd IS NOT NULL",
            rounded("mean_icd"),
            this_run(run)?
        ),
    })
}

/// `chart_trend_by_cut`'s rows: per cut, its records, failures,
/// conformity (all its rules' failures over all their applications) and
/// IGCD (section 4), for this run and the current runs of the
/// [`TREND_CUTS`] − 1 cuts before it, a retracted cut left out. This
/// run's records and IGCD are the flip's own (`summary`, with `s`), read
/// before the flip and before the scratch rows the IGCD of a dataset
/// without entities comes from are deleted.
pub fn trend_by_cut(run: &Run<'_>, s: &Summary<'_>) -> Result<Statement, Error> {
    let dataset = quote_text(run.dataset)?;
    let cut = run.cut.literal();
    let now = summary(
        run,
        &Summary {
            started_ms: None,
            ..*s
        },
    )?;
    Ok(Statement {
        sql: format!(
            "WITH latest AS (SELECT cut, max_by(run_id, run_seq) AS run_id \
             FROM {GOLD}.\"run_summary\" WHERE dataset = {dataset} AND cut < {cut} GROUP BY cut), \
             earlier AS (SELECT s.cut, s.run_id, s.records, s.igcd FROM {GOLD}.\"run_summary\" s \
             JOIN latest c ON s.cut = c.cut AND s.run_id = c.run_id \
             WHERE s.dataset = {dataset} AND s.records IS NOT NULL \
             ORDER BY s.cut DESC LIMIT {before}), \
             points AS (SELECT * FROM earlier UNION ALL \
             SELECT {cut}, {run_id}, b.records, b.igcd FROM ({now}) AS b (job_id, records, \
             duration_ms, rules_commit, reported_at, igcd, entities, band_high, band_medium, \
             band_low)) \
             SELECT p.cut, p.records, coalesce(sum(r.failures), 0), {conformity}, {igcd} \
             FROM points p LEFT JOIN {GOLD}.\"rule_results\" r \
             ON r.dataset = {dataset} AND r.cut = p.cut AND r.run_id = p.run_id \
             GROUP BY p.cut, p.records, p.igcd",
            before = TREND_CUTS - 1,
            run_id = quote_text(run.run_id)?,
            now = now.sql,
            conformity = conformity("sum(r.failures)", "sum(r.applies)"),
            igcd = rounded("p.igcd"),
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use quality_rules_sql::Cut;

    fn run(cut: &Cut) -> Run<'_> {
        Run {
            dataset: "loans",
            cut,
            run_id: "r2",
            run_seq: 7,
        }
    }

    const THIS_RUN: &str = "dataset = 'loans' AND cut = DATE '2026-10-31' AND run_id = 'r2'";

    #[test]
    fn the_rule_charts_read_this_runs_rows() {
        let cut = Cut::parse("2026-10-31").unwrap();
        let r = run(&cut);
        for s in [
            failures_by_field(&r).unwrap().sql,
            failures_by_dimension(&r).unwrap().sql,
        ] {
            assert!(
                s.contains(&format!("{GOLD}.\"rule_results\" WHERE {THIS_RUN}")),
                "{s}"
            );
        }
        let icd = lowest_icd(&r).unwrap().sql;
        assert!(icd.ends_with(&format!("WHERE {THIS_RUN} AND mean_icd IS NOT NULL")));
        assert!(icd.contains("round(CAST(mean_icd AS DECIMAL(38, 18)), 4)"));
        let rule = conformity_by_rule(&r, &[]).unwrap().sql;
        assert!(
            rule.contains("CASE WHEN r.applies > 0 THEN"),
            "no conformity without applies"
        );
        assert!(
            rule.contains("CAST(NULL AS VARCHAR) FROM"),
            "no text without alerts"
        );
        assert!(rule.ends_with(
            "WHERE r.dataset = 'loans' AND r.cut = DATE '2026-10-31' AND r.run_id = 'r2'"
        ));
    }

    #[test]
    fn the_trend_takes_this_runs_summary_and_the_earlier_current_runs() {
        let cut = Cut::parse("2026-10-31").unwrap();
        let s = Summary {
            job_id: "r2",
            rules_commit: "abc",
            silver: "s",
            started_ms: Some("1"),
        };
        let t = trend_by_cut(&run(&cut), &s).unwrap().sql;
        assert!(t.contains("WHERE dataset = 'loans' AND cut < DATE '2026-10-31' GROUP BY cut"));
        assert!(t.contains("s.records IS NOT NULL ORDER BY s.cut DESC LIMIT 11"));
        assert!(t.contains("SELECT DATE '2026-10-31', 'r2', b.records, b.igcd FROM (SELECT 'r2'"));
        assert!(
            t.contains("(SELECT count(*) FROM s), CAST(NULL AS BIGINT)"),
            "no duration"
        );
        assert!(
            t.contains("LEFT JOIN"),
            "a cut without rules keeps its point"
        );
        assert!(!t.contains('?'));
    }
}
