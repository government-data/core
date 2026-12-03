//! The findings' statements on Trino (decision 0090, step 11): by one
//! `UNNEST` over the scratch rows, with the previous cut's join; with many
//! rules, in parts of consecutive rules (tier A, when `QD_TRINO_URL` names
//! a Trino: CI's has a `memory` catalog named `lake`).

mod trino;

use quality::mapping::Mapping;
use quality_rules_compile::{compile, Compiled, FieldType, Schema};
use quality_rules_sql::{Cut, Tables};
use quality_rules_trino::{
    finding_groups, findings, findings_parts, measured, queues, rule_results, rule_results_parts,
    Findings, IcdRule, FINDINGS_TERMS_PER_STATEMENT, SCRATCH,
};
use serde_json::Value;
use trino::{rows, run, url, Answer};

const MAPPING: &str = "dataset: loans
source: loans
fields:
  Doc: { column: doc, type: text, semantic: document, roles: [entity] }
  Type: { column: kind, type: text, roles: [segment, dimension] }
  Phone: { column: phone, type: text, priority: critical, expires: true }
  Amount: { column: amount, type: number, priority: high }
  Updated: { column: updated, type: date, roles: [updated] }
";

const RULES: &str = "dataset: loans
rules:
  - { id: P1, field: Phone, check: required, severity: blocking, alert: a }
  - { id: A1, field: Amount, check: required, severity: major, alert: a }
  - id: X1
    check: expression
    fails: Amount > 1000 AND Type = 'PN'
    dimension: consistency
    severity: minor
    alert: a
";

const JOB: &str = "0b9c6a1e-0000-4000-8000-000000000001";

fn cut() -> Cut {
    Cut::parse("2026-10-31").unwrap()
}

fn setup() -> (Mapping, Vec<IcdRule>) {
    let mapping = Mapping::parse(MAPPING).unwrap();
    let mut schema = Schema::default();
    for (name, t) in [
        ("Doc", FieldType::Text),
        ("Type", FieldType::Text),
        ("Phone", FieldType::Text),
        ("Amount", FieldType::Number),
        ("Updated", FieldType::Date),
    ] {
        schema.fields.insert(name.into(), t);
    }
    let file = quality_rules_model::parse(RULES).unwrap();
    let (compiled, problems) = compile(&file, &schema);
    assert!(problems.is_empty(), "{problems:?}");
    let rules = compiled
        .iter()
        .map(|c| IcdRule::of(c, &Tables::new(), &cut()).unwrap())
        .collect();
    (mapping, rules)
}

#[test]
fn the_findings_unnest_the_outcomes_and_carry_the_previous_since() {
    let (mapping, rules) = setup();
    let first = findings(JOB, &mapping, &rules, None, &cut()).unwrap();
    assert!(!first.sql.contains('?'));
    assert!(first
        .sql
        .contains("CROSS JOIN UNNEST(s.r) WITH ORDINALITY AS o(v, i)"));
    assert!(first
        .sql
        .contains("element_at(ARRAY['P1', 'A1', 'X1'], u.i)"));
    assert!(first.sql.ends_with("DATE '2026-10-31' AS since FROM f "));
    // No field is a cell (decision 0104): the lowest closeness, 0.2.
    assert!(first
        .sql
        .contains("(DOUBLE '1' - element_at(u.f, 1)) * DOUBLE '0.2'"));
    assert!(!first.sql.contains("element_at(c, "));
    assert!(
        first.sql.contains("WHEN 3 THEN greatest("),
        "X1 reads two fields"
    );
    for word in ["::", "GROUP BY ALL", "USING ("] {
        assert!(!first.sql.contains(word), "{word}");
    }
    let before = Findings {
        findings: "prev_f",
        groups: "prev_g",
    };
    let next = findings(JOB, &mapping, &rules, Some(before), &cut()).unwrap();
    assert!(next
        .sql
        .contains("LEFT JOIN prev_f q ON q.record = f.record AND q.rule = f.rule"));
    assert!(next.sql.contains("COALESCE(q.since, DATE '2026-10-31')"));
}

#[test]
fn the_groups_and_queues_read_the_cuts_findings() {
    let (mapping, _) = setup();
    let g = finding_groups(JOB, &mapping, "cur_f").unwrap();
    assert!(g.sql.contains(&format!(
        "SELECT r_key, 'Type', min(element_at(g, 1)) FROM {SCRATCH}"
    )));
    assert!(g.sql.contains("r_key IN (SELECT record FROM cur_f)"));
    let current = Findings {
        findings: "cur_f",
        groups: "cur_g",
    };
    let q = queues(&mapping, current, None).unwrap();
    assert!(q
        .sql
        .contains("FROM cur_f f JOIN cur_g g ON g.record = f.record"));
    assert!(!q.sql.contains("UNION ALL"));
    let before = Findings {
        findings: "prev_f",
        groups: "prev_g",
    };
    let q = queues(&mapping, current, Some(before)).unwrap();
    assert!(q
        .sql
        .contains("FROM prev_f p JOIN prev_g g ON g.record = p.record"));
    assert!(q.sql.contains("NOT EXISTS\n"), "{}", q.sql);
}

/// `n` synthetic rules over 100 text fields, rule `i` required on field
/// `i % 100` and, when `wide`, also reading the next `i % 4` fields.
fn many_compiled(n: usize, wide: bool) -> (Mapping, Vec<Compiled>) {
    let mut m = String::from("dataset: d\nsource: d\nfields:\n");
    let mut schema = Schema::default();
    for f in 0..100 {
        m.push_str(&format!("  F{f:02}: {{ column: c{f:02}, type: text }}\n"));
        schema.fields.insert(format!("F{f:02}"), FieldType::Text);
    }
    let mut y = String::from("dataset: d\nrules:\n");
    for i in 0..n {
        let more: Vec<String> = (1..=if wide { i % 4 } else { 0 })
            .map(|j| format!("F{:02} = 'x'", (i + j) % 100))
            .collect();
        let when = if more.is_empty() {
            String::new()
        } else {
            format!(", when: \"{}\"", more.join(" AND "))
        };
        y.push_str(&format!(
            "  - {{ id: R{i}, field: F{:02}, check: required{when}, severity: major, alert: a }}\n",
            i % 100
        ));
    }
    let (compiled, problems) = compile(&quality_rules_model::parse(&y).unwrap(), &schema);
    assert!(problems.is_empty(), "{problems:?}");
    (Mapping::parse(&m).unwrap(), compiled)
}

fn many(n: usize, wide: bool) -> (Mapping, Vec<IcdRule>) {
    let (mapping, compiled) = many_compiled(n, wide);
    let rules = compiled
        .iter()
        .map(|c| IcdRule::of(c, &Tables::new(), &cut()).unwrap())
        .collect();
    (mapping, rules)
}

#[test]
fn few_rules_keep_one_findings_statement() {
    let (mapping, rules) = setup();
    let parts = findings_parts(JOB, &mapping, &rules, None, &cut()).unwrap();
    assert_eq!(
        parts,
        [findings(JOB, &mapping, &rules, None, &cut()).unwrap()]
    );
    let none = findings_parts(JOB, &mapping, &[], None, &cut()).unwrap();
    assert_eq!(none.len(), 1);
    assert!(none[0].sql.contains("WHEN 0 THEN DOUBLE '0'"));
}

#[test]
fn many_rules_split_the_findings_by_consecutive_rules() {
    let (mapping, rules) = many(300, false);
    let parts = findings_parts(JOB, &mapping, &rules, None, &cut()).unwrap();
    let per = FINDINGS_TERMS_PER_STATEMENT;
    assert_eq!(parts.len(), 300_usize.div_ceil(per));
    assert!(parts[0]
        .sql
        .contains(&format!("UNNEST(slice(s.r, 1, {per})) WITH ORDINALITY")));
    assert!(parts[1]
        .sql
        .contains(&format!("UNNEST(slice(s.r, {}, {per})) WITH", per + 1)));
    assert!(parts[2].sql.contains(&format!(
        "UNNEST(slice(s.r, {}, {}))",
        2 * per + 1,
        300 - 2 * per
    )));
    // Each part names its own rules from 1; the fields keep their place.
    let first = format!("R{per}");
    assert!(parts[1]
        .sql
        .contains(&format!("element_at(ARRAY['{first}', ")));
    assert!(parts[1].sql.contains(&format!(
        "WHEN 1 THEN COALESCE(DOUBLE '0.5' * (DOUBLE '1' - element_at(u.f, {})",
        per % 100 + 1
    )));
    assert!(!parts[1].sql.contains(&format!("WHEN {} THEN", per + 1)));
}

#[test]
fn a_findings_part_holds_its_terms_budget() {
    let (mapping, rules) = many(400, true);
    let terms: usize = rules.iter().map(|r| r.reads.len()).sum();
    let parts = findings_parts(JOB, &mapping, &rules, None, &cut()).unwrap();
    assert!(parts.len() >= terms.div_ceil(FINDINGS_TERMS_PER_STATEMENT));
    let mut rules_seen = 0;
    for (n, p) in parts.iter().enumerate() {
        let held = p.sql.matches("element_at(u.f, ").count();
        assert!(held <= FINDINGS_TERMS_PER_STATEMENT, "{held}");
        if n + 1 < parts.len() {
            assert!(held > FINDINGS_TERMS_PER_STATEMENT - 4, "full but the last");
        }
        rules_seen += p.sql.matches(" THEN ").count();
    }
    assert_eq!(rules_seen, 400);
}

/// The scratch table (the install's DDL without the partitioning, which
/// the memory connector lacks) with `job`'s 60 synthetic rows once: each
/// failing about a third of `rules` rules, every tenth without a record.
async fn scratch(base: &str, job: &str, rules: usize, fields: usize) {
    let _ = run(base, "CREATE SCHEMA IF NOT EXISTS lake.quality_scratch").await;
    let ddl = quality_rules_trino::install()
        .into_iter()
        .find(|s| s.sql.contains(SCRATCH))
        .unwrap()
        .sql
        .replace(" WITH (partitioning = ARRAY['job_id'])", "");
    // Another test may be creating it at once: it is there either way.
    let _ = run(base, &ddl).await;
    let had = rows(
        base,
        &format!("SELECT count(*) FROM {SCRATCH} WHERE job_id = '{job}'"),
    )
    .await;
    if had[0][0] != 0 {
        return;
    }
    rows(
        base,
        &format!(
            "INSERT INTO {SCRATCH} (job_id, dataset, k, r_key, icd, r, f) \
             SELECT '{job}', 'd', 'k' || CAST(x AS VARCHAR), \
                    IF(x % 10 = 0, NULL, 'r' || CAST(x AS VARCHAR)), DOUBLE '0.5', \
                    transform(sequence(1, {rules}), i -> \
                        IF((i + x) % 7 = 0, NULL, (i * x) % 3 = 0)), \
                    transform(sequence(1, {fields}), i -> \
                        IF((i + x) % 5 = 0, NULL, CAST((i * x) % 10 AS DOUBLE) / 10)) \
               FROM UNNEST(sequence(1, 60)) AS t(x)"
        ),
    )
    .await;
}

/// A previous cut's findings: two failing again (record 3 fails rules 1
/// and 152 of [`scratch`]'s), earlier.
const BEFORE: Findings<'static> = Findings {
    findings: "(SELECT * FROM (VALUES ('r3', 'R0', DOUBLE '0', DATE '2026-08-31'), \
               ('r3', 'R151', DOUBLE '0', DATE '2026-09-30'), \
               ('r9', 'R399', DOUBLE '0', DATE '2026-07-31')) \
               AS p (record, rule, priority, since))",
    groups: "unused",
};

fn sorted(sql: &str) -> String {
    format!("SELECT * FROM ({sql}) x ORDER BY 1, 2, 3, 4")
}

fn union(parts: &[quality_rules_trino::Statement]) -> String {
    let all: Vec<String> = parts
        .iter()
        .map(|p| format!("SELECT * FROM ({})", p.sql))
        .collect();
    sorted(&all.join(" UNION ALL "))
}

#[tokio::test]
async fn the_findings_parts_give_the_one_statements_rows() {
    let Some(base) = url() else { return };
    let job = "0b9c6a1e-0000-4000-8000-0000000000f1";
    let (mapping, rules) = many(200, false);
    scratch(&base, job, 200, measured(&mapping, &rules).len()).await;
    let one = findings(job, &mapping, &rules, Some(BEFORE), &cut()).unwrap();
    let parts = findings_parts(job, &mapping, &rules, Some(BEFORE), &cut()).unwrap();
    assert!(parts.len() > 1);
    let want = rows(&base, &sorted(&one.sql)).await;
    assert!(want.len() > 1000, "{}", want.len());
    let carried = want.iter().filter(|r| r[3] != *"2026-10-31");
    assert_eq!(carried.count(), 2, "R0 and R151 carry their since");
    assert_eq!(rows(&base, &union(&parts)).await, want);
}

#[tokio::test]
async fn many_rules_findings_exceed_one_statement_but_not_their_parts() {
    let Some(base) = url() else { return };
    let job = "0b9c6a1e-0000-4000-8000-0000000000f2";
    let (mapping, rules) = many(400, true);
    scratch(&base, job, 400, measured(&mapping, &rules).len()).await;
    let one = findings(job, &mapping, &rules, Some(BEFORE), &cut()).unwrap();
    match run(
        &base,
        &format!("SELECT count(*), sum(priority) FROM ({})", one.sql),
    )
    .await
    {
        Answer::Error(e) => assert_eq!(e, "QUERY_EXCEEDED_COMPILER_LIMIT"),
        Answer::Rows(_) => panic!("one statement over 400 rules compiled"),
    }
    let parts = findings_parts(job, &mapping, &rules, Some(BEFORE), &cut()).unwrap();
    let got = rows(&base, &union(&parts)).await;
    let failed = rows(
        &base,
        &format!(
            "SELECT count(*) FROM {SCRATCH} s CROSS JOIN UNNEST(s.r) AS o(v) \
             WHERE s.job_id = '{job}' AND s.r_key IS NOT NULL AND o.v"
        ),
    )
    .await;
    assert_eq!(Value::from(got.len()), failed[0][0]);
}

/// 60 synthetic records over the fields `F00` to `F99`, some empty.
fn records() -> String {
    let cols: Vec<String> = (0..100)
        .map(|f| format!("IF((x + {f}) % 3 = 0, NULL, 'v' || CAST(x AS VARCHAR)) AS \"F{f:02}\""))
        .collect();
    format!(
        "(SELECT {} FROM UNNEST(sequence(1, 60)) AS t(x))",
        cols.join(", ")
    )
}

#[tokio::test]
async fn the_rule_results_parts_give_the_one_statements_rows() {
    let Some(base) = url() else { return };
    let from = records();
    let (_, compiled) = many_compiled(250, true);
    let t = Tables::new();
    let one = rule_results(&from, &compiled, &t, &cut()).unwrap();
    let parts = rule_results_parts(&from, &compiled, &t, &cut()).unwrap();
    assert_eq!(parts.len(), 2);
    let want = rows(&base, &sorted(&one.sql)).await;
    assert_eq!(want.len(), 250);
    assert_eq!(rows(&base, &union(&parts)).await, want);

    let (_, compiled) = many_compiled(600, false);
    let one = rule_results(&from, &compiled, &t, &cut()).unwrap();
    match run(&base, &one.sql).await {
        Answer::Error(e) => assert_eq!(e, "QUERY_EXCEEDED_COMPILER_LIMIT"),
        Answer::Rows(_) => panic!("one statement over 600 rules compiled"),
    }
    let parts = rule_results_parts(&from, &compiled, &t, &cut()).unwrap();
    assert_eq!(rows(&base, &union(&parts)).await.len(), 600);
}
