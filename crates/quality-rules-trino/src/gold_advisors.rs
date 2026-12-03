//! The advisors' chart tables (decision 0098, points 2 and 3): per
//! advisor of a client dataset, its score, what to fix first and its
//! corrections over the cuts, and the advisors' offices from the advisors'
//! own dataset. Written by evaluate after the findings and before the
//! scratch rows go, like the other charts (decision 0090, point 3.3).
//!
//! The advisor is the group of the mapping's `advisor` field, a dimension:
//! the scratch rows carry it in `g` and the findings in `finding_groups`,
//! so no statement reads silver for it. A record without an advisor counts
//! under `''`, as `group_metrics` does.

use quality::mapping::{FieldRole, Mapping};
use quality_rules_compile::Compiled;
use quality_rules_sql::quote_text;

use crate::findings::Findings;
use crate::gold::GOLD;
use crate::gold_charts::{this_run, TREND_CUTS};
use crate::gold_write::Run;
use crate::icd::{role, with_role, SCRATCH};
use crate::{quoted, Error, Statement};

/// A queue's SLA when none is set for it or its dimension (`sla_api`).
pub(crate) const DEFAULT_SLA_DAYS: u32 = 30;

/// The score's bands (decision 0095): red below 80, amber below 95.
const RED_BELOW: u32 = 80;
const AMBER_BELOW: u32 = 95;

/// The mapping's advisor field and its place among the dimensions (1-based,
/// as `g` holds them), if it has one.
pub fn advisor_field(mapping: &Mapping) -> Option<(&String, usize)> {
    let name = role(mapping, FieldRole::Advisor)?;
    let j = with_role(mapping, FieldRole::Dimension)
        .iter()
        .position(|d| *d == name)?;
    Some((name, j + 1))
}

/// The run's findings and the previous cut's, as relations.
#[derive(Debug, Clone, Copy)]
pub struct AdvisorFindings<'a> {
    pub current: Findings<'a>,
    pub previous: Option<Findings<'a>>,
}

fn job(job_id: &str) -> Result<String, Error> {
    Ok(format!(
        "{SCRATCH} s WHERE s.job_id = {}",
        quote_text(job_id)?
    ))
}

/// A finding's advisor: its group in the advisor's dimension.
fn grouped(f: &Findings<'_>, alias: &str, advisor: &str) -> Result<String, Error> {
    Ok(format!(
        "{} {alias} JOIN {} {alias}g ON {alias}g.record = {alias}.record \
         AND {alias}g.dimension = {}",
        f.findings,
        f.groups,
        quote_text(advisor)?
    ))
}

/// The advisors' queues' SLAs, the latest per group (the dimension's
/// own under a `NULL` group).
pub(crate) fn slas(run: &Run<'_>, advisor: &str) -> Result<String, Error> {
    Ok(format!(
        "(SELECT grp, max_by(days, updated_at) AS days FROM {GOLD}.\"remediation_slas\" \
         WHERE dataset = {} AND dimension = {} GROUP BY grp)",
        quote_text(run.dataset)?,
        quote_text(advisor)?
    ))
}

/// `chart_advisor_score`'s rows: per advisor, its active clients, the
/// failures of all its records, the mean record ICD of the active ones and
/// the score (100 × it, two decimals) with its band; its open findings,
/// those new at this cut, those of the previous cut now gone (closed),
/// those open past their SLA (the advisor's queue's, else its dimension's,
/// else 30 days), the previous cut's open ones and the closure rate.
pub fn advisor_score(
    run: &Run<'_>,
    mapping: &Mapping,
    job_id: &str,
    findings: AdvisorFindings<'_>,
) -> Result<Option<Statement>, Error> {
    let Some((advisor, j)) = advisor_field(mapping) else {
        return Ok(None);
    };
    let cut = run.cut.literal();
    let slas = slas(run, advisor)?;
    let previous = match findings.previous {
        Some(p) => format!(
            "SELECT COALESCE(pg.grp, '') AS advisor, count(*) AS open_before, \
             count(*) FILTER (WHERE c.record IS NULL) AS closed FROM {} \
             LEFT JOIN {} c ON c.record = p.record AND c.rule = p.rule GROUP BY 1",
            grouped(&p, "p", advisor)?,
            findings.current.findings
        ),
        None => "SELECT CAST(NULL AS VARCHAR) AS advisor, CAST(0 AS BIGINT) AS open_before, \
                 CAST(0 AS BIGINT) AS closed WHERE false"
            .to_string(),
    };
    let score = "round(100 * CAST(s.icd AS DECIMAL(38, 18)), 2)";
    Ok(Some(Statement {
        sql: format!(
            "WITH s AS (SELECT COALESCE(element_at(s.g, {j}), '') AS advisor, \
             count(*) FILTER (WHERE s.act) AS clients, \
             sum(cardinality(filter(s.r, x -> x))) AS failures, \
             avg(s.icd) FILTER (WHERE s.act) AS icd FROM {rows} GROUP BY 1), \
             o AS (SELECT COALESCE(fg.grp, '') AS advisor, count(*) AS open, \
             count(*) FILTER (WHERE f.since = {cut}) AS new, \
             count(*) FILTER (WHERE date_diff('day', f.since, {cut}) > \
             COALESCE(sg.days, sd.days, {DEFAULT_SLA_DAYS})) AS overdue FROM {current} \
             LEFT JOIN {slas} sg ON sg.grp = fg.grp LEFT JOIN {slas} sd ON sd.grp IS NULL \
             GROUP BY 1), \
             p AS ({previous}), \
             a AS (SELECT advisor FROM s UNION SELECT advisor FROM o UNION SELECT advisor FROM p) \
             SELECT a.advisor, COALESCE(s.clients, 0), COALESCE(s.failures, 0), \
             CAST(round(CAST(s.icd AS DECIMAL(38, 18)), 4) AS DOUBLE), \
             CAST({score} AS DOUBLE), \
             CASE WHEN s.icd IS NULL THEN NULL WHEN {score} < {RED_BELOW} THEN 'red' \
             WHEN {score} < {AMBER_BELOW} THEN 'amber' ELSE 'green' END, \
             COALESCE(o.open, 0), COALESCE(o.new, 0), COALESCE(p.closed, 0), \
             COALESCE(o.overdue, 0), COALESCE(p.open_before, 0), \
             CASE WHEN p.open_before > 0 THEN CAST(round(CAST(p.closed AS DECIMAL(38, 18)) \
             / p.open_before, 4) AS DOUBLE) END \
             FROM a LEFT JOIN s ON s.advisor = a.advisor LEFT JOIN o ON o.advisor = a.advisor \
             LEFT JOIN p ON p.advisor = a.advisor",
            rows = job(job_id)?,
            current = grouped(&findings.current, "f", advisor)?,
        ),
    }))
}

/// `chart_advisor_fields`' rows: per advisor and rule, the rule's field,
/// dimension and severity (the run's `rule_results`), the failures of the
/// advisor's records, its open findings, those new at this cut, their
/// priority summed (decision 0059: the order of what to fix first) and
/// the rule's text (its `alert`).
pub fn advisor_fields(
    run: &Run<'_>,
    mapping: &Mapping,
    job_id: &str,
    rules: &[Compiled],
    current: Findings<'_>,
) -> Result<Option<Statement>, Error> {
    let Some((advisor, j)) = advisor_field(mapping) else {
        return Ok(None);
    };
    let ids = rules
        .iter()
        .map(|r| quote_text(&r.id))
        .collect::<Result<Vec<_>, _>>()?;
    let texts = rules
        .iter()
        .filter_map(|r| r.alert.as_ref().map(|a| (r.id.as_str(), a.as_str())))
        .map(|(id, a)| Ok(format!("({}, {})", quote_text(id)?, quote_text(a)?)))
        .collect::<Result<Vec<_>, Error>>()?;
    let texts = if texts.is_empty() {
        "SELECT CAST(NULL AS VARCHAR) AS id, CAST(NULL AS VARCHAR) AS text WHERE false".to_string()
    } else {
        format!(
            "SELECT * FROM (VALUES {}) AS t (id, text)",
            texts.join(", ")
        )
    };
    let cut = run.cut.literal();
    Ok(Some(Statement {
        sql: format!(
            "WITH fa AS (SELECT COALESCE(element_at(s.g, {j}), '') AS advisor, \
             element_at(CAST(ARRAY[{ids}] AS ARRAY(VARCHAR)), o.i) AS rule, \
             count(*) AS failures FROM {SCRATCH} s \
             CROSS JOIN UNNEST(s.r) WITH ORDINALITY AS o (v, i) \
             WHERE s.job_id = {job} AND o.v GROUP BY 1, 2), \
             fo AS (SELECT COALESCE(fg.grp, '') AS advisor, f.rule, count(*) AS open, \
             count(*) FILTER (WHERE f.since = {cut}) AS new, sum(f.priority) AS priority \
             FROM {found} GROUP BY 1, 2), \
             k AS (SELECT COALESCE(fa.advisor, fo.advisor) AS advisor, \
             COALESCE(fa.rule, fo.rule) AS rule, COALESCE(fa.failures, 0) AS failures, \
             COALESCE(fo.open, 0) AS open, COALESCE(fo.new, 0) AS new, \
             COALESCE(fo.priority, DOUBLE '0') AS priority \
             FROM fa FULL JOIN fo ON fo.advisor = fa.advisor AND fo.rule = fa.rule), \
             rr AS (SELECT rule, field, dimension, severity FROM {GOLD}.\"rule_results\" \
             WHERE {this}), \
             t AS ({texts}) \
             SELECT k.advisor, rr.field, k.rule, rr.dimension, rr.severity, k.failures, k.open, \
             k.new, k.priority, t.text FROM k LEFT JOIN rr ON rr.rule = k.rule \
             LEFT JOIN t ON t.id = k.rule",
            ids = ids.join(", "),
            job = quote_text(job_id)?,
            found = grouped(&current, "f", advisor)?,
            this = this_run(run)?,
        ),
    }))
}

/// `chart_advisor_timeline`'s rows: per advisor and cut, its active
/// clients and their mean ICD (the score's trend), its findings opened,
/// closed and still open and the previous cut's open ones, from this run's `chart_advisor_score`
/// and the current runs of the [`TREND_CUTS`] − 1 cuts before it (the
/// window of `trend_by_cut`), a retracted cut left out.
pub fn advisor_timeline(run: &Run<'_>, mapping: &Mapping) -> Result<Option<Statement>, Error> {
    if advisor_field(mapping).is_none() {
        return Ok(None);
    }
    let dataset = quote_text(run.dataset)?;
    let cut = run.cut.literal();
    Ok(Some(Statement {
        sql: format!(
            "WITH latest AS (SELECT cut, max_by(run_id, run_seq) AS run_id \
             FROM {GOLD}.\"run_summary\" WHERE dataset = {dataset} AND cut < {cut} GROUP BY cut), \
             earlier AS (SELECT s.cut, s.run_id FROM {GOLD}.\"run_summary\" s \
             JOIN latest c ON s.cut = c.cut AND s.run_id = c.run_id \
             WHERE s.dataset = {dataset} AND s.records IS NOT NULL \
             ORDER BY s.cut DESC LIMIT {before}) \
             SELECT a.advisor, a.cut, a.clients, a.icd, a.new, a.closed, a.open, a.open_before \
             FROM {GOLD}.\"chart_advisor_score\" a JOIN earlier e \
             ON a.cut = e.cut AND a.run_id = e.run_id WHERE a.dataset = {dataset} \
             UNION ALL SELECT advisor, cut, clients, icd, new, closed, open, open_before \
             FROM {GOLD}.\"chart_advisor_score\" WHERE {this}",
            before = TREND_CUTS - 1,
            this = this_run(run)?,
        ),
    }))
}

/// `chart_advisor_offices`' rows, on the advisors' dataset (the one whose
/// mapping marks `advisor_office`, keyed by the advisor code): each
/// advisor code, trimmed as a dimension's group is, and its office.
pub fn advisor_offices(silver: &str, mapping: &Mapping) -> Result<Option<Statement>, Error> {
    let (Some(office), [key]) = (role(mapping, FieldRole::AdvisorOffice), &mapping.key[..]) else {
        return Ok(None);
    };
    let trimmed = |name: &str| -> Result<String, Error> {
        Ok(format!(
            "NULLIF(trim(BOTH ' ' FROM CAST({} AS VARCHAR)), '')",
            quoted(name)?
        ))
    };
    Ok(Some(Statement {
        sql: format!(
            "SELECT a.advisor, max(a.office) FROM (SELECT {} AS advisor, {} AS office \
             FROM {silver}) a WHERE a.advisor IS NOT NULL GROUP BY a.advisor",
            trimmed(key)?,
            trimmed(office)?
        ),
    }))
}

#[cfg(test)]
#[path = "gold_advisors_tests.rs"]
mod tests;
