//! The checked e-mail domains' chart (decision 0097; decision 0090, point
//! 3.3): per e-mail field its `domain_resolves` rules check, the domains of
//! the records they evaluate (fail or pass, not skip), with their records
//! and their state in `lake.quality_ref.email_domains`. Only domains and
//! counts leave Trino, never an address; a domain with fewer than
//! [`EMAIL_DOMAINS_FEWEST`] records, which could name a person through a
//! corporate domain, is counted with the others of its field and state.

use quality_rules_compile::Compiled;
use quality_rules_sql::{
    email_domain, expr_at, quote_ident, quote_text, rule_at, Cut, Engine, Tables, EMAIL_DOMAINS,
};

use crate::domains::checked_value;
use crate::{Error, Statement};

/// The fewest records a domain shows by name in the chart; one with fewer
/// is one of the `grouped` row of its field and state.
pub const EMAIL_DOMAINS_FEWEST: u64 = 5;

/// Each field's checked value and the results of the rules that check it,
/// in the rules' order: a field two rules check counts a record once, when
/// either evaluates it.
fn by_field(
    rules: &[&Compiled],
    tables: &Tables,
    cut: &Cut,
) -> Result<Vec<(String, String, Vec<String>)>, Error> {
    let mut fields: Vec<(String, String, Vec<String>)> = Vec::new();
    for r in rules {
        let Some(x) = checked_value(r) else { continue };
        let sql = |e| Error::Rule(r.id.clone(), e);
        let value = expr_at(x, Engine::Trino, tables, cut).map_err(sql)?.text;
        let result = rule_at(r, Engine::Trino, tables, cut).map_err(sql)?.text;
        let name = r.field.clone().unwrap_or_else(|| r.id.clone());
        match fields.iter_mut().find(|(n, _, _)| *n == name) {
            Some((_, _, results)) => results.push(result),
            None => fields.push((name, value, vec![result])),
        }
    }
    Ok(fields)
}

/// `chart_email_domains`' rows over `from` (the cut's pinned records) for
/// the `domain_resolves` rules among `rules`; `None` when there is none.
/// A domain's state is the table's: `does_not_resolve` when a row says so
/// (as the rule fails it), else `resolves` when one says so, else
/// `unknown` (not checked, or the resolver had no answer); a value without
/// a domain is `no_domain`.
pub fn email_domains_chart(
    from: &str,
    rules: &[&Compiled],
    tables: &Tables,
    cut: &Cut,
) -> Result<Option<Statement>, Error> {
    let fields = by_field(rules, tables, cut)?;
    if fields.is_empty() {
        return Ok(None);
    }
    let mut values = Vec::new();
    for (name, value, results) in &fields {
        let evaluated = results
            .iter()
            .map(|r| format!("({r}) IS NOT NULL"))
            .collect::<Vec<_>>()
            .join(" OR ");
        values.push(format!(
            "SELECT {} AS field, nullif({}, '') AS domain FROM {from} WHERE {evaluated}",
            quote_text(name)?,
            email_domain(value)
        ));
    }
    let table = EMAIL_DOMAINS
        .iter()
        .map(|p| quote_ident(p))
        .collect::<Result<Vec<_>, _>>()?
        .join(".");
    let fewest = EMAIL_DOMAINS_FEWEST;
    Ok(Some(Statement {
        sql: format!(
            "WITH e AS (SELECT field, domain, count(*) AS records FROM ({values}) v \
             GROUP BY field, domain), \
             d AS (SELECT \"domain\" AS domain, \
             CASE WHEN bool_or(\"resolves\" = FALSE) THEN 'does_not_resolve' \
             WHEN bool_or(\"resolves\") THEN 'resolves' ELSE 'unknown' END AS state, \
             max_by(\"reason\", \"checked_at\") AS reason \
             FROM {table} WHERE \"domain\" IS NOT NULL GROUP BY \"domain\"), \
             j AS (SELECT e.field, e.domain, e.records, \
             CASE WHEN e.domain IS NULL THEN 'no_domain' ELSE coalesce(d.state, 'unknown') END \
             AS state, d.reason, e.domain IS NOT NULL AND e.records < {fewest} AS grouped \
             FROM e LEFT JOIN d ON e.domain = d.domain) \
             SELECT field, if(grouped, NULL, domain), state, if(grouped, NULL, reason), \
             sum(records), count(domain), grouped FROM j \
             GROUP BY field, state, grouped, if(grouped, NULL, domain), if(grouped, NULL, reason)",
            values = values.join(" UNION ALL "),
        ),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use quality_rules_compile::{compile, FieldType, Schema};

    fn rules(yaml: &str) -> Vec<Compiled> {
        let mut schema = Schema::default();
        for f in ["Email", "Work", "Code"] {
            schema.fields.insert(f.into(), FieldType::Text);
        }
        let file = quality_rules_model::parse(yaml).unwrap();
        let (compiled, problems) = compile(&file, &schema);
        assert!(problems.is_empty(), "{problems:?}");
        compiled
    }

    #[test]
    fn the_chart_reads_each_checked_field_once_and_groups_the_small_domains() {
        let all = rules(
            "dataset: clients\nrules:\n  \
             - { id: E1, field: Email, check: domain_resolves }\n  \
             - { id: E2, field: Email, check: domain_resolves, severity: minor }\n  \
             - { id: W, field: Work, check: domain_resolves }\n  \
             - { id: C, field: Code, check: required }\n",
        );
        let refs: Vec<&Compiled> = all.iter().collect();
        let cut = Cut::parse("2026-10-31").unwrap();
        let sql = email_domains_chart("s", &refs, &Tables::new(), &cut)
            .unwrap()
            .unwrap()
            .sql;
        assert_eq!(sql.matches("FROM s WHERE").count(), 2, "{sql}");
        assert!(sql.contains("SELECT 'Email' AS field"));
        assert!(sql.contains("SELECT 'Work' AS field"));
        assert!(!sql.contains("\"Code\""), "only the checked fields");
        assert!(
            sql.contains(") IS NOT NULL OR ("),
            "two rules on Email: either"
        );
        assert!(sql.contains("e.records < 5 AS grouped"));
        assert!(sql.contains("FROM \"lake\".\"quality_ref\".\"email_domains\""));
        let none = rules("dataset: clients\nrules:\n  - { id: C, field: Code, check: required }\n");
        let refs: Vec<&Compiled> = none.iter().collect();
        assert!(email_domains_chart("s", &refs, &Tables::new(), &cut)
            .unwrap()
            .is_none());
    }
}
