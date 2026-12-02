//! The views people read over gold (decision 0090, point 4): each table's
//! rows of its cut's current run, and the entities only aggregated.

use crate::gold::{DETAILS, GOLD, RUN_SUMMARY};
use crate::Statement;

fn plain(sql: String) -> Statement {
    Statement { sql }
}

/// `current_run` and one `v_<table>` per table, `SECURITY INVOKER`, so
/// people's row filters apply: the rows of each cut's current run.
pub(crate) fn current_views() -> Vec<Statement> {
    let mut out = vec![plain(format!(
        "CREATE OR REPLACE VIEW {GOLD}.\"current_run\" SECURITY INVOKER AS \
         SELECT dataset, cut, max_by(run_id, run_seq) AS run_id \
         FROM \"gold\".\"quality_gold\".\"run_summary\" GROUP BY dataset, cut"
    ))];
    for t in std::iter::once(&RUN_SUMMARY).chain(DETAILS) {
        out.push(plain(format!(
            "CREATE OR REPLACE VIEW {GOLD}.\"v_{n}\" SECURITY INVOKER AS \
             SELECT t.* FROM \"gold\".\"quality_gold\".\"{n}\" t \
             JOIN \"gold\".\"quality_gold\".\"current_run\" r \
             ON t.dataset = r.dataset AND t.cut = r.cut AND t.run_id = r.run_id",
            n = t.name
        )));
    }
    out
}

/// The entities only aggregated (decision 0090, ruling 73): people read
/// these, never `entity_icd`'s rows, so the views run as their owner
/// (`SECURITY DEFINER`); people's row filter by dataset applies to them.
pub(crate) fn entity_views() -> Vec<Statement> {
    let e = "\"gold\".\"quality_gold\".\"v_entity_icd\"";
    [
        (
            "v_icd_distribution",
            format!(
                "SELECT dataset, cut, round(least(floor(icd * 20), 19) / 20, 2) AS from_icd, \
                 count(*) AS entities FROM {e} WHERE icd IS NOT NULL GROUP BY 1, 2, 3"
            ),
        ),
        (
            "v_bands_by_segment",
            format!(
                "SELECT dataset, cut, segment, count(*) FILTER (WHERE band = 'high') AS high, \
                 count(*) FILTER (WHERE band = 'medium') AS medium, \
                 count(*) FILTER (WHERE band = 'low') AS low, count(*) AS entities \
                 FROM {e} WHERE band IS NOT NULL GROUP BY 1, 2, 3"
            ),
        ),
        (
            "v_band_transitions",
            format!(
                "WITH c AS (SELECT dataset, cut, lag(cut) OVER (PARTITION BY dataset ORDER BY cut) \
                 AS previous FROM \"gold\".\"quality_gold\".\"current_run\") \
                 SELECT c.dataset, c.cut, p.band AS from_band, n.band AS to_band, \
                 count(*) AS entities FROM c JOIN {e} n ON n.dataset = c.dataset AND n.cut = c.cut \
                 JOIN {e} p ON p.dataset = c.dataset AND p.cut = c.previous AND p.entity = n.entity \
                 WHERE n.band IS NOT NULL AND p.band IS NOT NULL GROUP BY 1, 2, 3, 4"
            ),
        ),
    ]
    .into_iter()
    .map(|(name, body)| {
        plain(format!(
            "CREATE OR REPLACE VIEW {GOLD}.\"{name}\" SECURITY DEFINER AS {body}"
        ))
    })
    .collect()
}

/// Each advisor's office at the latest cut the advisors' dataset gives it
/// (decision 0098): the office filter of the advisors' dashboard reads it
/// beside the per-advisor charts. `SECURITY INVOKER`: people's row filter
/// on `dataset` applies to the offices' rows.
pub(crate) fn advisor_office_view() -> Statement {
    plain(format!(
        "CREATE OR REPLACE VIEW {GOLD}.\"v_advisor_office\" SECURITY INVOKER AS \
         SELECT advisor, max_by(office, cut) AS office \
         FROM \"gold\".\"quality_gold\".\"v_chart_advisor_offices\" GROUP BY advisor"
    ))
}
