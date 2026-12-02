//! The rule charts' rows on Trino (tier A, when `QD_TRINO_URL` is set;
//! `lake` is a memory catalog): on the fixture of the PostgreSQL charts'
//! test (`crates/quality/tests/chart_api.rs`, "a chart's rows come from the
//! cut asked or the latest"), the Trino forms give the rows the PostgreSQL
//! forms give there, with an earlier attempt and a retracted cut that the
//! trend leaves out. Synthetic names only.

mod trino;

use quality_rules_trino::{
    conformity_by_rule, failures_by_dimension, failures_by_field, insert, install, lowest_icd,
    trend_by_cut, Cut, Run, Statement, Summary, DETAILS, GOLD, SCRATCH,
};
use serde_json::{json, Value};
use trino::{rows, url};

/// The dataset's name, new per run: the memory catalog keeps earlier
/// runs' rows while its Trino lives.
fn d() -> &'static str {
    static D: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    D.get_or_init(|| {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        format!("charts_{}", t.as_nanos())
    })
}

async fn create(base: &str) {
    rows(base, &format!("CREATE SCHEMA IF NOT EXISTS {GOLD}")).await;
    rows(base, "CREATE SCHEMA IF NOT EXISTS lake.quality_scratch").await;
    let names = [
        "\"run_summary\" (",
        "\"rule_results\" (",
        "\"field_quality\" (",
        "\"entity_icd\" (",
        "\"chart_trend_by_cut\" (",
        "\"chart_conformity_by_rule\" (",
        "\"chart_failures_by_dimension\" (",
        "\"chart_failures_by_field\" (",
        "\"chart_lowest_icd\" (",
        SCRATCH,
    ];
    for t in names {
        let ddl = install()
            .into_iter()
            .find(|s| s.sql.contains(t))
            .unwrap()
            .sql;
        let ddl = ddl.split(" WITH (partitioning").next().unwrap().to_string();
        rows(base, &ddl).await;
    }
}

async fn fixture(base: &str) {
    let d = d();
    for sql in [
        // The earlier cut's current run (r0), an earlier attempt of it
        // (old) and a retracted cut (its tombstone, no records).
        format!(
            "INSERT INTO {GOLD}.\"run_summary\" (dataset, cut, run_id, run_seq, records, igcd) \
             VALUES ('{d}', DATE '2026-02-28', 'r0', 2, 90, 0.8e0), \
             ('{d}', DATE '2026-02-28', 'old', 1, 5, 0.1e0), \
             ('{d}', DATE '2026-01-31', 't', 3, NULL, NULL)"
        ),
        format!(
            "INSERT INTO {GOLD}.\"rule_results\" \
             (dataset, cut, run_id, rule, applies, failures, field, dimension, severity) VALUES \
             ('{d}', DATE '2026-02-28', 'r0', 'L-01', 90, 9, NULL, NULL, 'major'), \
             ('{d}', DATE '2026-02-28', 'old', 'L-01', 5, 5, NULL, NULL, 'major'), \
             ('{d}', DATE '2026-03-31', 'r1', 'L-01', 100, 10, 'Amount', 'validity', 'major'), \
             ('{d}', DATE '2026-03-31', 'r1', 'L-02', 100, 30, 'Amount', 'completeness', 'major'), \
             ('{d}', DATE '2026-03-31', 'r1', 'L-03', 0, 0, 'Term', 'validity', 'major')"
        ),
        // This run's entities: the IGCD is their mean, 0.82.
        format!(
            "INSERT INTO {GOLD}.\"entity_icd\" (dataset, cut, run_id, entity, icd, band) VALUES \
             ('{d}', DATE '2026-03-31', 'r1', 'h1', 0.8e0, 'medium'), \
             ('{d}', DATE '2026-03-31', 'r1', 'h2', 0.84e0, 'medium')"
        ),
        format!(
            "INSERT INTO {GOLD}.\"field_quality\" (dataset, cut, run_id, field, mean_icd) VALUES \
             ('{d}', DATE '2026-03-31', 'r1', 'Amount', 0.123456e0), \
             ('{d}', DATE '2026-03-31', 'r1', 'Term', 0.98765e0), \
             ('{d}', DATE '2026-03-31', 'r1', 'Note', NULL)"
        ),
    ] {
        rows(base, &sql).await;
    }
}

/// Three rules as compiled, two with an alert.
fn rules() -> Vec<quality_rules_compile::Compiled> {
    use quality_rules_compile::{compile, FieldType, Schema};
    let yaml = "dataset: loans\nrules:\n  \
                - { id: L-01, field: Amount, check: required, alert: \"Campo vacío\" }\n  \
                - { id: L-02, field: Amount, check: required, alert: \"Amount's empty\" }\n  \
                - { id: L-03, field: Term, check: required }\n";
    let mut schema = Schema::default();
    schema.fields.insert("Amount".into(), FieldType::Text);
    schema.fields.insert("Term".into(), FieldType::Text);
    let (compiled, problems) = compile(&quality_rules_model::parse(yaml).unwrap(), &schema);
    assert!(problems.is_empty(), "{problems:?}");
    compiled
}

/// Writes `body`'s rows into `table` for `run`, then reads them back in
/// the PostgreSQL form's order (`order`).
async fn chart(base: &str, table: &str, run: &Run<'_>, body: Statement, order: &str) -> Value {
    let t = DETAILS.iter().find(|t| t.name == table).unwrap();
    rows(base, &insert(t, run, &body).unwrap().sql).await;
    let cols: Vec<&str> = t.columns.iter().map(|(n, _)| *n).collect();
    let got = rows(
        base,
        &format!(
            "SELECT {} FROM {GOLD}.\"{table}\" WHERE dataset = '{}' AND run_id = '{}' \
             ORDER BY {order}",
            cols.join(", "),
            d(),
            run.run_id
        ),
    )
    .await;
    Value::from(got)
}

#[tokio::test]
async fn the_rule_charts_give_the_postgresql_forms_rows() {
    let Some(base) = url() else { return };
    create(&base).await;
    fixture(&base).await;
    let cut = Cut::parse("2026-03-31").unwrap();
    let run = Run {
        dataset: d(),
        cut: &cut,
        run_id: "r1",
        run_seq: 4,
    };
    let by_field = chart(
        &base,
        "chart_failures_by_field",
        &run,
        failures_by_field(&run).unwrap(),
        "failures DESC, field",
    )
    .await;
    assert_eq!(by_field, json!([["Amount", 2, 200, 40], ["Term", 1, 0, 0]]));

    // The rules' texts, their alerts: one with a quote, one without.
    let by_rule = conformity_by_rule(&run, &rules()).unwrap();
    let by_rule = chart(
        &base,
        "chart_conformity_by_rule",
        &run,
        by_rule,
        "conformity NULLS LAST, rule",
    )
    .await;
    assert_eq!(
        by_rule,
        json!([
            [
                "L-02",
                "Amount",
                "completeness",
                "major",
                100,
                30,
                0.7,
                "Amount's empty"
            ],
            [
                "L-01",
                "Amount",
                "validity",
                "major",
                100,
                10,
                0.9,
                "Campo vacío"
            ],
            ["L-03", "Term", "validity", "major", 0, 0, null, null],
        ])
    );

    // The earlier cut, whose rule has no dimension.
    let older_cut = Cut::parse("2026-02-28").unwrap();
    let older = Run {
        cut: &older_cut,
        run_id: "r0",
        ..run
    };
    let body = failures_by_dimension(&older).unwrap();
    let by_dimension = chart(
        &base,
        "chart_failures_by_dimension",
        &older,
        body,
        "failures DESC",
    )
    .await;
    assert_eq!(by_dimension, json!([[null, "major", 1, 90, 9]]));

    // The trend: this run's records and IGCD from the flip's own summary,
    // the earlier cut's current run; neither the attempt nor the
    // retracted cut.
    let s = Summary {
        job_id: "j-charts",
        rules_commit: "c1",
        silver: "UNNEST(sequence(1, 100)) AS t (x)",
        started_ms: None,
    };
    let trend = chart(
        &base,
        "chart_trend_by_cut",
        &run,
        trend_by_cut(&run, &s).unwrap(),
        "for_cut",
    )
    .await;
    assert_eq!(
        trend,
        json!([
            ["2026-02-28", 90, 9, 0.9, 0.8],
            ["2026-03-31", 100, 40, 0.8, 0.82],
        ])
    );

    // Each field's mean ICD to four decimals as PostgreSQL's numeric
    // rounds it (0.98765 → 0.9877), a field with none left out.
    let icd = chart(
        &base,
        "chart_lowest_icd",
        &run,
        lowest_icd(&run).unwrap(),
        "icd, field",
    )
    .await;
    assert_eq!(icd, json!([["Amount", 0.1235], ["Term", 0.9877]]));
}
