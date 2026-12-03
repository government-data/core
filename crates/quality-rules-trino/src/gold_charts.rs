//! The chart tables (decision 0090, point 3.3; decision 0089, point 2.1):
//! each chart's rows for the cut, computed over gold by the evaluation's
//! last statements, before the flip, and `dataset_charts`, which charts of
//! the catalog the dataset meets. So far the two charts of the quality
//! dimensions (decision 0095); the others' Trino forms come later.

use quality::charts::CATALOG;
use quality::mapping::Mapping;
use quality_rules_sql::quote_text;

use crate::gold::GOLD;
use crate::gold_write::Run;
use crate::{Error, Statement};

/// The cuts `dimensions_by_cut` shows, this one included.
pub const TREND_CUTS: usize = 12;

/// What a chart of the dimensions needs beyond field roles: the dataset
/// declares measures.
pub const MEASURES: &str = "measures";

/// What the e-mail domains' chart needs beyond field roles: an approved
/// rule of the `domain_resolves` pattern (decision 0097).
pub const DOMAIN_RESOLVES: &str = "domain_resolves";

/// A `dimension_values` column over the active records (decision 0104, as
/// the SFC's cells read them): the `*_active` column, or the every-record
/// one in rows written before the active columns existed (`n_active`
/// NULL). Without an `active` field both are the same.
fn active(prefix: &str, column: &str) -> String {
    format!(
        "CASE WHEN {prefix}n_active IS NULL THEN {prefix}{column} \
         ELSE {prefix}{column}_active END"
    )
}

/// `chart_dimensions_by_field`'s rows: the run's `dimension_values` over
/// the active records, the figure (field × dimension) and the table under
/// it.
pub fn dimensions_by_field(run: &Run<'_>) -> Result<Statement, Error> {
    let cols = ["n", "hits", "hits_2", "sum_a", "sum_b", "value"]
        .map(|c| active("", c))
        .join(", ");
    Ok(Statement {
        sql: format!(
            "SELECT field, dimension, kind, {cols}, lower_better \
             FROM {GOLD}.\"dimension_values\" WHERE {}",
            this_run(run)?
        ),
    })
}

/// `chart_dimensions_by_cut`'s rows: per cut and dimension, the plain mean
/// of its fields' values over the active records and how many fields have
/// one, over this run's rows and the current runs of the [`TREND_CUTS`] − 1
/// cuts before it.
pub fn dimensions_by_cut(run: &Run<'_>) -> Result<Statement, Error> {
    let dataset = quote_text(run.dataset)?;
    let cut = run.cut.literal();
    Ok(Statement {
        sql: format!(
            "WITH earlier AS (SELECT cut, max_by(run_id, run_seq) AS run_id \
             FROM {GOLD}.\"run_summary\" WHERE dataset = {dataset} AND cut < {cut} \
             GROUP BY cut ORDER BY cut DESC LIMIT {before}), \
             v AS (SELECT d.cut, d.dimension, {earlier_value} AS value, d.lower_better \
             FROM {GOLD}.\"dimension_values\" d JOIN earlier e \
             ON d.cut = e.cut AND d.run_id = e.run_id WHERE d.dataset = {dataset} \
             UNION ALL SELECT cut, dimension, {now_value} AS value, lower_better \
             FROM {GOLD}.\"dimension_values\" WHERE {now}) \
             SELECT cut, dimension, count(value), avg(value), bool_or(lower_better) \
             FROM v GROUP BY cut, dimension",
            before = TREND_CUTS - 1,
            now = this_run(run)?,
            earlier_value = active("d.", "value"),
            now_value = active("", "value"),
        ),
    })
}

pub(crate) fn this_run(run: &Run<'_>) -> Result<String, Error> {
    this_run_of(run, "")
}

/// [`this_run`] over the columns of the table aliased `alias` (`r.`).
pub(crate) fn this_run_of(run: &Run<'_>, alias: &str) -> Result<String, Error> {
    Ok(format!(
        "{alias}dataset = {} AND {alias}cut = {} AND {alias}run_id = {}",
        quote_text(run.dataset)?,
        run.cut.literal(),
        quote_text(run.run_id)?
    ))
}

/// Two named queries for a `WITH`: `latest`, each earlier cut's current
/// run, and `previous` (`cut`, `run_id`), the previous evaluated cut's,
/// a retracted cut (its tombstone has no records) left out; empty on a
/// first cut.
pub(crate) fn previous_run(run: &Run<'_>) -> Result<String, Error> {
    let dataset = quote_text(run.dataset)?;
    Ok(format!(
        "latest AS (SELECT cut, max_by(run_id, run_seq) AS run_id \
         FROM {GOLD}.\"run_summary\" WHERE dataset = {dataset} AND cut < {cut} GROUP BY cut), \
         previous AS (SELECT s.cut, s.run_id FROM {GOLD}.\"run_summary\" s \
         JOIN latest l ON s.cut = l.cut AND s.run_id = l.run_id \
         WHERE s.dataset = {dataset} AND s.records IS NOT NULL ORDER BY s.cut DESC LIMIT 1)",
        cut = run.cut.literal()
    ))
}

/// `dataset_charts`' rows: each chart of the catalog, whether the dataset
/// meets it and what it needs, from the mapping's roles, whether it
/// declares measures and whether a rule checks e-mail domains (`domains`).
pub fn dataset_charts(
    mapping: &Mapping,
    measured: bool,
    domains: bool,
) -> Result<Statement, Error> {
    let held = held(mapping, measured, domains);
    let mut rows = Vec::new();
    for c in CATALOG {
        let met = c.needs.iter().all(|n| held.contains(n));
        let needs = c
            .needs
            .iter()
            .map(|n| quote_text(n))
            .collect::<Result<Vec<_>, _>>()?;
        rows.push(format!(
            "({}, {met}, CAST(ARRAY[{}] AS ARRAY(VARCHAR)))",
            quote_text(c.id)?,
            needs.join(", ")
        ));
    }
    Ok(Statement {
        sql: format!(
            "SELECT * FROM (VALUES {}) AS t (chart, met, needs)",
            rows.join(", ")
        ),
    })
}

/// What the dataset holds that charts need: its fields' roles,
/// [`MEASURES`] when it declares measures and [`DOMAIN_RESOLVES`] when a
/// rule checks e-mail domains.
fn held(mapping: &Mapping, measured: bool, domains: bool) -> Vec<&'static str> {
    let mut held: Vec<&str> = mapping
        .fields
        .values()
        .flat_map(|f| f.value.roles.iter().map(|r| r.name()))
        .collect();
    if measured {
        held.push(MEASURES);
    }
    if domains {
        held.push(DOMAIN_RESOLVES);
    }
    held
}

/// Whether the dataset meets the chart `id` of the catalog (an unknown id
/// is not met).
pub fn meets(mapping: &Mapping, measured: bool, domains: bool, id: &str) -> bool {
    let held = held(mapping, measured, domains);
    CATALOG
        .iter()
        .find(|c| c.id == id)
        .is_some_and(|c| c.needs.iter().all(|n| held.contains(n)))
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

    #[test]
    fn the_dimension_charts_read_this_run_and_the_earlier_current_runs() {
        let cut = Cut::parse("2026-10-31").unwrap();
        let by_field = dimensions_by_field(&run(&cut)).unwrap().sql;
        assert!(by_field
            .ends_with("WHERE dataset = 'loans' AND cut = DATE '2026-10-31' AND run_id = 'r2'"));
        let by_cut = dimensions_by_cut(&run(&cut)).unwrap().sql;
        assert!(by_cut.contains("cut < DATE '2026-10-31' GROUP BY cut ORDER BY cut DESC LIMIT 11"));
        assert!(
            by_cut.contains("avg(value)"),
            "the plain mean of the fields"
        );
        assert!(!by_cut.contains('?'));
        // Over the active records (decision 0104), older rows by their own.
        assert!(by_field.contains("CASE WHEN n_active IS NULL THEN value ELSE value_active END"));
        assert!(
            by_cut.contains("CASE WHEN d.n_active IS NULL THEN d.value ELSE d.value_active END")
        );
    }

    #[test]
    fn dataset_charts_says_which_the_dataset_meets() {
        let mapping = Mapping::parse(
            "dataset: d\nsource: d\nfields:\n  U: { column: u, type: date, roles: [updated] }\n",
        )
        .unwrap();
        let none = dataset_charts(&mapping, false, false).unwrap().sql;
        assert_eq!(none.matches("), (").count() + 1, CATALOG.len());
        assert!(none.contains("('update_recency', true, CAST(ARRAY['updated']"));
        assert!(none.contains("('dimensions_by_field', false, CAST(ARRAY['measures']"));
        assert!(none.contains("('trend_by_cut', true, CAST(ARRAY[] AS ARRAY(VARCHAR)))"));
        assert!(none.contains("('email_domains', false, CAST(ARRAY['domain_resolves']"));
        assert!(meets(&mapping, false, false, "update_recency"));
        assert!(!meets(&mapping, false, false, "icd_distribution"));
        assert!(!meets(&mapping, false, false, "email_domains"));
        assert!(meets(&mapping, false, true, "email_domains"));
        let some = dataset_charts(&mapping, true, true).unwrap().sql;
        assert!(some.contains("('dimensions_by_cut', true, "));
        assert!(some.contains("('email_domains', true, "));
    }
}
