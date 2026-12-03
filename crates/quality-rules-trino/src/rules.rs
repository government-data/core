//! Every rule over a cut in one pass: per rule, the records it fails, those
//! it passes and those it skips (`NULL`), from the same tree DuckDB's SQL
//! comes from.

use quality_rules_compile::Compiled;
use quality_rules_sql::{quote_text, Cut, Engine, Tables};

use crate::{Error, Statement};

/// One row: for each rule in order, its failing, passing and skipped
/// counts (`bigint`), over `from` (a pinned relation) at `cut`.
pub fn rule_counts(
    from: &str,
    rules: &[Compiled],
    tables: &Tables,
    cut: &Cut,
) -> Result<Statement, Error> {
    let mut columns = Vec::new();
    let mut counts = Vec::new();
    for (i, rule) in rules.iter().enumerate() {
        let sql = quality_rules_sql::rule_at(rule, Engine::Trino, tables, cut)
            .map_err(|e| Error::Rule(rule.id.clone(), e))?;
        columns.push(format!("{} AS \"r{i}\"", sql.text));
        counts.push(format!(
            "count(*) FILTER (WHERE \"r{i}\"), count(*) FILTER (WHERE NOT \"r{i}\"), \
             count(*) FILTER (WHERE \"r{i}\" IS NULL)"
        ));
    }
    if rules.is_empty() {
        columns.push("1 AS \"r\"".into());
        counts.push("count(*)".into());
    }
    Ok(Statement {
        sql: format!(
            "WITH r AS (SELECT {} FROM {from}) SELECT {} FROM r",
            columns.join(", "),
            counts.join(", ")
        ),
    })
}

/// `rule_results`' rows over `from` (ruling 40: written into gold by an
/// `INSERT … SELECT`, never read back): per rule its id, the records it
/// applies to (failing or passing), those failing, and its field, pattern,
/// dimension and severity as compiled, in gold's column order.
pub fn rule_results(
    from: &str,
    rules: &[Compiled],
    tables: &Tables,
    cut: &Cut,
) -> Result<Statement, Error> {
    let counts = rule_counts(from, rules, tables, cut)?;
    if rules.is_empty() {
        return Ok(Statement {
            sql: format!(
                "SELECT CAST(NULL AS VARCHAR), CAST(NULL AS BIGINT), CAST(NULL AS BIGINT), \
                 CAST(NULL AS VARCHAR), CAST(NULL AS VARCHAR), CAST(NULL AS VARCHAR), \
                 CAST(NULL AS VARCHAR) FROM ({}) c WHERE false",
                counts.sql
            ),
        });
    }
    // One array per column, zipped by `UNNEST`: the per-rule metadata are
    // constants and the counts plain columns. An array of one `ROW` per
    // rule exceeded Trino's code generator limit
    // (`QUERY_EXCEEDED_COMPILER_LIMIT`) on datasets with many rules.
    let mut names = Vec::new();
    let mut cols: [Vec<String>; 7] = Default::default();
    for (i, rule) in rules.iter().enumerate() {
        names.push(format!("f{i}, p{i}, s{i}"));
        let field = match &rule.field {
            Some(f) => quote_text(f)?,
            None => "CAST(NULL AS VARCHAR)".into(),
        };
        let row = [
            quote_text(&rule.id)?,
            format!("f{i} + p{i}"),
            format!("f{i}"),
            field,
            quote_text(rule.pattern.name())?,
            quote_text(rule.dimension.name())?,
            quote_text(rule.severity.name())?,
        ];
        for (col, value) in cols.iter_mut().zip(row) {
            col.push(value);
        }
    }
    let arrays: Vec<String> = cols
        .iter()
        .map(|c| format!("ARRAY[{}]", c.join(", ")))
        .collect();
    Ok(Statement {
        sql: format!(
            "SELECT u.rule, u.applies, u.failures, u.field, u.pattern, u.dimension, u.severity \
             FROM ({}) AS c ({}) CROSS JOIN UNNEST({}) \
             AS u (rule, applies, failures, field, pattern, dimension, severity)",
            counts.sql,
            names.join(", "),
            arrays.join(", ")
        ),
    })
}

/// The rules one `rule_results` statement counts at most: three counts
/// per rule in one aggregation, which on Trino 484 exceeded its code
/// generator's limit (`QUERY_EXCEEDED_COMPILER_LIMIT`) from 480 rules;
/// this keeps under half of it.
pub const RULE_RESULTS_PER_STATEMENT: usize = 200;

/// [`rule_results`]' rows as several statements of at most
/// [`RULE_RESULTS_PER_STATEMENT`] consecutive rules, each a pass over
/// `from`, in the rules' order; their union is [`rule_results`]' rows.
/// One statement when there are none.
pub fn rule_results_parts(
    from: &str,
    rules: &[Compiled],
    tables: &Tables,
    cut: &Cut,
) -> Result<Vec<Statement>, Error> {
    if rules.is_empty() {
        return Ok(vec![rule_results(from, rules, tables, cut)?]);
    }
    rules
        .chunks(RULE_RESULTS_PER_STATEMENT)
        .map(|part| rule_results(from, part, tables, cut))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use quality_rules_compile::{compile, FieldType, Schema};

    #[test]
    fn the_counts_are_three_per_rule_with_the_cut_written_in() {
        let yaml = "dataset: loans\nrules:\n  \
                    - { id: R1, field: Code, check: required, severity: major, alert: a }\n  \
                    - { id: R2, check: expression, fails: Opened > :cut, dimension: validity, severity: minor, alert: a }\n";
        let mut schema = Schema::default();
        schema.fields.insert("Code".into(), FieldType::Text);
        schema.fields.insert("Opened".into(), FieldType::Date);
        let file = quality_rules_model::parse(yaml).unwrap();
        let (compiled, problems) = compile(&file, &schema);
        assert!(problems.is_empty(), "{problems:?}");
        let cut = Cut::parse("2026-10-31").unwrap();
        let s = rule_counts("t", &compiled, &Tables::new(), &cut).unwrap();
        assert_eq!(
            s.sql.matches("\"Opened\" > DATE '2026-10-31'").count(),
            2,
            "the fails and its negation: {}",
            s.sql
        );
        assert!(!s.sql.contains('?'));
        assert!(s.sql.starts_with("WITH r AS (SELECT "));
        assert!(s
            .sql
            .contains("AS \"r1\" FROM t) SELECT count(*) FILTER (WHERE \"r0\")"));
        assert!(s.sql.contains("trim(BOTH concat(' ', chr(160)) FROM"));
        assert_eq!(s.sql.matches("count(*) FILTER").count(), 6);
        let r = rule_results("t", &compiled, &Tables::new(), &cut).unwrap();
        assert!(!r.sql.contains('?'));
        assert!(r
            .sql
            .contains(") AS c (f0, p0, s0, f1, p1, s1) CROSS JOIN UNNEST(ARRAY["));
        assert!(
            r.sql.contains(
                "CROSS JOIN UNNEST(ARRAY['R1', 'R2'], ARRAY[f0 + p0, f1 + p1], ARRAY[f0, f1], \
                 ARRAY['Code', CAST(NULL AS VARCHAR)], ARRAY['required', 'expression'], \
                 ARRAY['completeness', 'validity'], ARRAY['major', 'minor']) AS u ("
            ),
            "{}",
            r.sql
        );
        assert!(!r.sql.contains("ROW("), "no one row per rule");
        let none = rule_results("t", &[], &Tables::new(), &cut).unwrap();
        assert!(none.sql.ends_with("c WHERE false"));
    }

    #[test]
    fn many_rules_count_in_parts_of_consecutive_rules() {
        let mut schema = Schema::default();
        schema.fields.insert("Code".into(), FieldType::Text);
        let n = RULE_RESULTS_PER_STATEMENT * 2 + 1;
        let mut yaml = String::from("dataset: loans\nrules:\n");
        for i in 0..n {
            yaml.push_str(&format!(
                "  - {{ id: R{i}, field: Code, check: required, alert: a }}\n"
            ));
        }
        let (compiled, problems) = compile(&quality_rules_model::parse(&yaml).unwrap(), &schema);
        assert!(problems.is_empty(), "{problems:?}");
        let cut = Cut::parse("2026-10-31").unwrap();
        let t = Tables::new();
        let parts = rule_results_parts("t", &compiled, &t, &cut).unwrap();
        assert_eq!(parts.len(), 3);
        let per = RULE_RESULTS_PER_STATEMENT;
        for (k, p) in parts.iter().enumerate() {
            let held = p.sql.matches("count(*) FILTER").count() / 3;
            assert_eq!(held, if k < 2 { per } else { 1 });
            assert!(p.sql.contains(&format!("UNNEST(ARRAY['R{}', ", k * per)) || k == 2);
        }
        assert!(parts[2]
            .sql
            .contains(&format!("UNNEST(ARRAY['R{}'], ", 2 * per)));
        let few = rule_results_parts("t", &compiled[..2], &t, &cut).unwrap();
        assert_eq!(few, [rule_results("t", &compiled[..2], &t, &cut).unwrap()]);
        let none = rule_results_parts("t", &[], &t, &cut).unwrap();
        assert_eq!(none, [rule_results("t", &[], &t, &cut).unwrap()]);
    }
}
