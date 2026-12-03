//! The entity, recency and profiling charts' rows (decision 0090, point
//! 3.3; decision 0089, point 2.1): `icd_distribution`, `bands_by_segment`,
//! `band_transitions`, `update_recency` and `profiling`, ported from the
//! PostgreSQL forms the core's chart routes ran until decision 0103, over
//! the run's gold rows (and, for the transitions, the previous cut's
//! current run), written before the flip. Entities reach these tables only
//! as counts. Shares and bins are rounded in decimal arithmetic, as those
//! forms rounded.

use quality_rules_sql::quote_text;

use crate::gold::GOLD;
use crate::gold_charts::{this_run, this_run_of};
use crate::gold_write::Run;
use crate::{Error, Statement};

/// `expr` rounded to `places` decimals in decimal arithmetic, as a double.
fn rounded(expr: &str, places: u8) -> String {
    format!("CAST(round(CAST({expr} AS DECIMAL(38, 18)), {places}) AS DOUBLE)")
}

/// `chart_icd_distribution`'s rows: the run's entities by ICD in bins of
/// 0.05 named by their start, an ICD of 1 in the last (guide, section 8).
pub fn icd_distribution(run: &Run<'_>) -> Result<Statement, Error> {
    Ok(Statement {
        sql: format!(
            "SELECT {}, count(*) FROM {GOLD}.\"entity_icd\" WHERE {} AND icd IS NOT NULL \
             GROUP BY 1",
            rounded("least(floor(icd * 20), 19) / 20", 2),
            this_run(run)?
        ),
    })
}

/// `chart_bands_by_segment`'s rows: per segment, its entities in each band
/// and in all (section 9).
pub fn bands_by_segment(run: &Run<'_>) -> Result<Statement, Error> {
    Ok(Statement {
        sql: format!(
            "SELECT segment, count(*) FILTER (WHERE band = 'high'), \
             count(*) FILTER (WHERE band = 'medium'), count(*) FILTER (WHERE band = 'low'), \
             count(*) FROM {GOLD}.\"entity_icd\" WHERE {} AND band IS NOT NULL GROUP BY segment",
            this_run(run)?
        ),
    })
}

/// `chart_band_transitions`'s rows: the entities by their band in the
/// previous evaluated cut (its current run, a retracted cut left out) and
/// in this run, matched by their keyed hash; none on a first cut (section
/// 10).
pub fn band_transitions(run: &Run<'_>) -> Result<Statement, Error> {
    let dataset = quote_text(run.dataset)?;
    let cut = run.cut.literal();
    Ok(Statement {
        sql: format!(
            "WITH latest AS (SELECT cut, max_by(run_id, run_seq) AS run_id \
             FROM {GOLD}.\"run_summary\" WHERE dataset = {dataset} AND cut < {cut} GROUP BY cut), \
             previous AS (SELECT s.cut, s.run_id FROM {GOLD}.\"run_summary\" s \
             JOIN latest l ON s.cut = l.cut AND s.run_id = l.run_id \
             WHERE s.dataset = {dataset} AND s.records IS NOT NULL ORDER BY s.cut DESC LIMIT 1) \
             SELECT p.band, n.band, count(*) FROM {GOLD}.\"entity_icd\" n \
             JOIN previous v ON true \
             JOIN {GOLD}.\"entity_icd\" p ON p.dataset = {dataset} AND p.cut = v.cut \
             AND p.run_id = v.run_id AND p.entity = n.entity \
             WHERE n.dataset = {dataset} AND n.cut = {cut} AND n.run_id = {run_id} \
             AND n.band IS NOT NULL AND p.band IS NOT NULL GROUP BY 1, 2",
            run_id = quote_text(run.run_id)?,
        ),
    })
}

/// `chart_update_recency`'s rows: the records by the age of the updated
/// field at the cut, in [`crate::RECENCY_BANDS`] bands (`b1`, dated after
/// the cut, to `b7`, older than two years) and `empty` last, with each
/// band's position (section 11).
pub fn update_recency(run: &Run<'_>) -> Result<Statement, Error> {
    let this = this_run(run)?;
    Ok(Statement {
        sql: format!(
            "SELECT 'b' || CAST(u.o AS VARCHAR), u.n, u.o FROM {GOLD}.\"field_quality\" \
             CROSS JOIN UNNEST(recency) WITH ORDINALITY AS u (n, o) \
             WHERE {this} AND recency IS NOT NULL \
             UNION ALL SELECT 'empty', empty, BIGINT '99' FROM {GOLD}.\"field_quality\" \
             WHERE {this} AND recency IS NOT NULL"
        ),
    })
}

/// `chart_profiling`'s rows: each field with the cut's records (`silver`'s,
/// as the flip's summary counts them), its empties and their share, its
/// distinct values, its commonest shape and that shape's share of the
/// filled values (section 18).
pub fn profiling(run: &Run<'_>, silver: &str) -> Result<Statement, Error> {
    Ok(Statement {
        sql: format!(
            "SELECT f.field, s.records, f.empty, \
             CASE WHEN s.records > 0 THEN {empty_share} END, f.distinct_values, f.pattern, \
             f.floating, CASE WHEN s.records > f.empty THEN {pattern_share} END \
             FROM {GOLD}.\"field_quality\" f CROSS JOIN (SELECT count(*) AS records FROM {silver}) s \
             WHERE {this}",
            empty_share = rounded("CAST(f.empty AS DECIMAL(38, 18)) / s.records", 4),
            pattern_share = rounded(
                "CAST(f.pattern_count AS DECIMAL(38, 18)) / (s.records - f.empty)",
                4
            ),
            this = this_run_of(run, "f.")?,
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
    fn the_entity_charts_count_this_runs_entities() {
        let cut = Cut::parse("2026-10-31").unwrap();
        let r = run(&cut);
        let bins = icd_distribution(&r).unwrap().sql;
        assert!(bins.contains(&format!("WHERE {THIS_RUN} AND icd IS NOT NULL GROUP BY 1")));
        assert!(bins.contains("least(floor(icd * 20), 19) / 20"));
        let bands = bands_by_segment(&r).unwrap().sql;
        assert!(bands.ends_with(&format!(
            "WHERE {THIS_RUN} AND band IS NOT NULL GROUP BY segment"
        )));
        let moves = band_transitions(&r).unwrap().sql;
        assert!(moves.contains("s.records IS NOT NULL ORDER BY s.cut DESC LIMIT 1"));
        assert!(moves.contains("AND p.entity = n.entity"));
        assert!(moves.contains("n.cut = DATE '2026-10-31' AND n.run_id = 'r2'"));
    }

    #[test]
    fn recency_and_profiling_read_this_runs_fields() {
        let cut = Cut::parse("2026-10-31").unwrap();
        let r = run(&cut);
        let age = update_recency(&r).unwrap().sql;
        assert!(age.contains("UNNEST(recency) WITH ORDINALITY AS u (n, o)"));
        assert_eq!(
            age.matches(&format!("WHERE {THIS_RUN} AND recency IS NOT NULL"))
                .count(),
            2
        );
        let profile = profiling(&r, "s").unwrap().sql;
        assert!(profile.contains("(SELECT count(*) AS records FROM s) s"));
        assert!(profile.ends_with(
            "WHERE f.dataset = 'loans' AND f.cut = DATE '2026-10-31' AND f.run_id = 'r2'"
        ));
    }
}
