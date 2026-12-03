//! The SFC, groups, distribution and queues charts' rows on Trino (tier A,
//! when `QD_TRINO_URL` is set; `lake` is a memory catalog): on hand-made
//! gold rows, the rows the PostgreSQL forms (removed by decision 0103) gave
//! for the same rows, counted by hand. Synthetic names only.

mod trino;

use quality_rules_trino::{
    dimensions_by_cut, dimensions_by_field, groups_changed, groups_p_chart, insert, install,
    largest_groups, outliers_by_group, psi_by_decile, remediation_queues, requeue, sfc_view,
    superseded_queues, Cut, Run, Statement, DETAILS, GOLD,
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
        format!("groups_{}", t.as_nanos())
    })
}

async fn create(base: &str) {
    rows(base, &format!("CREATE SCHEMA IF NOT EXISTS {GOLD}")).await;
    let tables = [
        "run_summary",
        "dimension_values",
        "group_metrics",
        "distribution_checks",
        "queue_findings",
        "remediation_slas",
        "chart_sfc_view",
        "chart_dimensions_by_field",
        "chart_dimensions_by_cut",
        "chart_groups_p_chart",
        "chart_largest_groups",
        "chart_groups_changed",
        "chart_outliers_by_group",
        "chart_psi_by_decile",
        "chart_remediation_queues",
    ];
    for t in tables {
        let ddl = install()
            .into_iter()
            .find(|s| s.sql.contains(&format!("\"{t}\" (")))
            .unwrap()
            .sql;
        let ddl = ddl.split(" WITH (partitioning").next().unwrap().to_string();
        rows(base, &ddl).await;
    }
}

async fn fixture(base: &str) {
    let d = d();
    let (now, before) = ("DATE '2026-10-31'", "DATE '2026-09-30'");
    // This cut's percentiles 0, 2, …, 200; the previous cut's 0, 1, …, 100.
    let cur = "transform(sequence(0, 100), x -> CAST(2 * x AS DOUBLE))";
    let prev = "transform(sequence(0, 100), x -> CAST(x AS DOUBLE))";
    for sql in [
        // The previous cut's current run (p1) and an earlier attempt (p0).
        format!(
            "INSERT INTO {GOLD}.\"run_summary\" (dataset, cut, run_id, run_seq, records) VALUES \
             ('{d}', {before}, 'p1', 2, 140), ('{d}', {before}, 'p0', 1, 140)"
        ),
        // The dimensions over the active records; over every record they
        // would all pass.
        format!(
            "INSERT INTO {GOLD}.\"dimension_values\" (dataset, cut, run_id, field, dimension, \
             kind, value, n_active, hits_active, hits_2_active, sum_a_active, sum_b_active, \
             value_active) VALUES \
             ('{d}', {now}, 'r1', 'Phone', 'completeness', NULL, 0e0, 100, 5, NULL, NULL, NULL, 0.05e0), \
             ('{d}', {now}, 'r1', 'Phone', 'validity', 'phone', 1e0, 100, 11, NULL, NULL, NULL, 0.89e0), \
             ('{d}', {now}, 'r1', 'Income', 'accuracy', 'income', 1e0, 10, 1, 1, NULL, NULL, 0.9e0), \
             ('{d}', {now}, 'r1', 'Income', 'consistency', NULL, 1e0, 10, NULL, NULL, 100e0, 105e0, 0.95e0), \
             ('{d}', {now}, 'r1', 'Fax', 'completeness', NULL, 0e0, 0, 0, NULL, NULL, NULL, NULL), \
             ('{d}', {now}, 'r1', 'Email', 'uniqueness', NULL, 1e0, 7, 1, NULL, NULL, NULL, 6e0 / 7)"
        ),
        format!(
            "INSERT INTO {GOLD}.\"group_metrics\" (dataset, cut, run_id, dimension, grp, \
             records, serious, mean_icd) VALUES \
             ('{d}', {now}, 'r1', 'Type', 'A', 100, 10, 0.9e0), \
             ('{d}', {now}, 'r1', 'Type', 'B', 50, 20, 0.8e0), \
             ('{d}', {now}, 'r1', 'Type', 'C', 200, 70, 0.7e0), \
             ('{d}', {now}, 'r1', 'Type', '', 10, 1, 0.5e0), \
             ('{d}', {before}, 'p1', 'Type', 'A', 100, 20, 0.9e0), \
             ('{d}', {before}, 'p1', 'Type', 'B', 40, 20, 0.8e0), \
             ('{d}', {before}, 'p0', 'Type', 'C', 100, 90, 0.1e0)"
        ),
        format!(
            "INSERT INTO {GOLD}.\"distribution_checks\" (dataset, cut, run_id, variable, \
             dimension, grp, percentiles, records, low, high) VALUES \
             ('{d}', {now}, 'r1', 'Amount', '', '', {cur}, NULL, NULL, NULL), \
             ('{d}', {before}, 'p1', 'Amount', '', '', {prev}, NULL, NULL, NULL), \
             ('{d}', {now}, 'r1', 'Amount', 'Type', 'A', NULL, 100, 2, 3), \
             ('{d}', {now}, 'r1', 'Amount', 'Type', 'B', NULL, 50, 0, 1)"
        ),
        format!(
            "INSERT INTO {GOLD}.\"queue_findings\" (dataset, cut, run_id, dimension, grp, since, \
             open, resolved, priority) VALUES \
             ('{d}', {now}, 'r1', 'Type', 'A', {before}, 3, 1, 1.5e0), \
             ('{d}', {now}, 'r1', 'Type', 'A', {now}, 2, 0, 0.25e0), \
             ('{d}', {now}, 'r1', 'Type', 'B', DATE '2026-08-31', 1, 2, 0.123456e0)"
        ),
        // Group A's own SLA and the dimension's; an older SLA of A is
        // replaced by the latest.
        format!(
            "INSERT INTO {GOLD}.\"remediation_slas\" (dataset, run_id, dimension, grp, days, \
             updated_at) VALUES \
             ('{d}', 's1', 'Type', 'A', 20, TIMESTAMP '2026-10-02 00:00:00 UTC'), \
             ('{d}', 's0', 'Type', 'A', 90, TIMESTAMP '2026-10-01 00:00:00 UTC'), \
             ('{d}', 's1', 'Type', NULL, 60, TIMESTAMP '2026-10-02 00:00:00 UTC')"
        ),
    ] {
        rows(base, &sql).await;
    }
}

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
async fn the_sfc_groups_distribution_and_queues_charts_give_the_postgresql_forms_rows() {
    let Some(base) = url() else { return };
    create(&base).await;
    fixture(&base).await;
    let cut = Cut::parse("2026-10-31").unwrap();
    let run = Run {
        dataset: d(),
        cut: &cut,
        run_id: "r1",
        run_seq: 4,
    };
    sfc(&base, &run).await;

    // p̄ = 100 / 350; Laney's σz from the moving range of z, groups by
    // size (B, A, C); the empty group left out.
    let body = groups_p_chart(&run).unwrap();
    let p = chart(&base, "chart_groups_p_chart", &run, body, "grp").await;
    assert_eq!(
        p,
        json!([
            ["Type", "A", 100, 10, 0.1, 0.2857, 0.0, 1.0, "in"],
            ["Type", "B", 50, 20, 0.4, 0.2857, 0.0, 1.0, "in"],
            ["Type", "C", 200, 70, 0.35, 0.2857, 0.0, 0.7964, "in"],
        ])
    );

    let body = largest_groups(&run).unwrap();
    let largest = chart(&base, "chart_largest_groups", &run, body, "grp").await;
    assert_eq!(
        largest,
        json!([
            ["Type", "", 10, 1, 0.1, 0.5],
            ["Type", "A", 100, 10, 0.1, 0.9],
            ["Type", "B", 50, 20, 0.4, 0.8],
            ["Type", "C", 200, 70, 0.35, 0.7],
        ])
    );

    // Against the previous cut's current run only (C was in an earlier
    // attempt of it), the groups in both cuts.
    let body = groups_changed(&run).unwrap();
    let changed = chart(&base, "chart_groups_changed", &run, body, "grp").await;
    assert_eq!(
        changed,
        json!([["Type", "A", 0.2, 0.1, -0.1], ["Type", "B", 0.5, 0.4, -0.1]])
    );

    let body = outliers_by_group(&run).unwrap();
    let outliers = chart(&base, "chart_outliers_by_group", &run, body, "grp").await;
    assert_eq!(
        outliers,
        json!([
            ["Amount", "Type", "A", 100, 2, 3, 0.05],
            ["Amount", "Type", "B", 50, 0, 1, 0.02],
        ])
    );

    // The previous deciles hold 10 % each; this cut, twice as wide, puts
    // 5 % in each of the first nine and 55 % in the last.
    let body = psi_by_decile(&run).unwrap();
    let psi = chart(&base, "chart_psi_by_decile", &run, body, "decile").await;
    let want: Vec<Value> = (1..=10)
        .map(|k| {
            let now = if k == 10 { 0.55 } else { 0.05 };
            json!(["Amount", k, 0.1, now, 1.0791])
        })
        .collect();
    assert_eq!(psi, Value::from(want));

    // A by its own latest SLA (20 days: the 31-day-old findings are
    // overdue), B by the dimension's (60 days: 61 days old).
    let body = remediation_queues(&run).unwrap();
    let queues = chart(&base, "chart_remediation_queues", &run, body, "grp").await;
    assert_eq!(
        queues,
        json!([
            ["Type", "A", 5, 3, 1, 31, 20, 1.75, 4],
            ["Type", "B", 1, 1, 2, 61, 60, 0.1235, 4],
        ])
    );

    slas_rewrite(&base).await;
}

/// The SFC's cells (decision 0104) from the dimensions over the active
/// records.
async fn sfc(base: &str, run: &Run<'_>) {
    // Six cells, three pass: 95 % filled, exactly 90 % (accuracy, half
    // records: 10 − (1 + 1) / 2 = 9 of 10) and consistency's 95 % (no
    // records to miss); 89 % and 6 of 7 miss one record each; a cell
    // without active records has no value and misses nothing.
    let body = sfc_view(run).unwrap();
    let sfc = chart(base, "chart_sfc_view", run, body, "field, dimension").await;
    let (cells, summary) = (6, json!([6, 3, 0.5, "below"]));
    let row = |cell: Value| {
        let mut r = cell.as_array().unwrap().clone();
        r.extend(summary.as_array().unwrap().iter().cloned());
        Value::from(r)
    };
    assert_eq!(
        sfc,
        Value::from(
            [
                json!([
                    "Email",
                    "uniqueness",
                    null,
                    7,
                    6.0,
                    0.8571,
                    false,
                    1,
                    0,
                    -0.0429
                ]),
                json!(["Fax", "completeness", null, 0, 0.0, null, false, 0, 0, null]),
                json!(["Income", "accuracy", "income", 10, 9.0, 0.9, true, 0, 0, 0.0]),
                json!([
                    "Income",
                    "consistency",
                    null,
                    10,
                    null,
                    0.95,
                    true,
                    null,
                    null,
                    0.05
                ]),
                json!([
                    "Phone",
                    "completeness",
                    null,
                    100,
                    95.0,
                    0.95,
                    true,
                    0,
                    5,
                    0.05
                ]),
                json!(["Phone", "validity", "phone", 100, 89.0, 0.89, false, 1, 0, -0.01]),
            ]
            .into_iter()
            .map(row)
            .collect::<Vec<_>>()
        )
    );
    assert_eq!(sfc.as_array().unwrap().len(), cells);

    // The dimension charts read the same active-record values (decision
    // 0104), not the every-record ones (`value`, 0 or 1 above).
    let body = dimensions_by_field(run).unwrap();
    let by_field = chart(
        base,
        "chart_dimensions_by_field",
        run,
        body,
        "field, dimension",
    )
    .await;
    let phone = by_field
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r[0] == "Phone" && r[1] == "validity");
    assert_eq!(
        phone,
        Some(&json!([
            "Phone", "validity", "phone", 100, 11, null, null, null, 0.89, null
        ]))
    );
    let body = dimensions_by_cut(run).unwrap();
    let by_cut = chart(base, "chart_dimensions_by_cut", run, body, "dimension").await;
    // Completeness: Phone 0.05 and Fax without a value; consistency 0.95.
    let means: Vec<(Value, Value, Value)> = by_cut
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r[1].clone(), r[2].clone(), r[3].clone()))
        .collect();
    assert!(
        means.contains(&(json!("completeness"), json!(1), json!(0.05))),
        "{means:?}"
    );
    assert!(
        means.contains(&(json!("consistency"), json!(1), json!(0.95))),
        "{means:?}"
    );
}

/// An `slas` job's rewrite of the queues chart, after the evaluate's rows
/// of run r1 (seq 4) above.
async fn slas_rewrite(base: &str) {
    // An `slas` job (run j1, seq 9) writes the cut's current run again
    // with its own SLAs only: A 40 days, the dimension 70; nobody overdue.
    for sql in [
        format!(
            "INSERT INTO {GOLD}.\"run_summary\" (dataset, cut, run_id, run_seq, records) \
             VALUES ('{d}', DATE '2026-10-31', 'r1', 4, 350)",
            d = d()
        ),
        format!(
            "INSERT INTO {GOLD}.\"remediation_slas\" (dataset, run_id, dimension, grp, days, \
             updated_at) VALUES ('{d}', 'j1', 'Type', 'A', 40, TIMESTAMP '2026-12-03 00:00:00 UTC'), \
             ('{d}', 'j1', 'Type', NULL, 70, TIMESTAMP '2026-12-03 00:00:00 UTC')",
            d = d()
        ),
        requeue(d(), "j1", 9).unwrap().sql,
    ] {
        rows(base, &sql).await;
    }
    let rewritten = rows(
        base,
        &format!(
            "SELECT cut, run_id, dimension, grp, open, overdue, resolved, oldest_days, sla_days, \
             priority, slas_seq FROM {GOLD}.\"chart_remediation_queues\" \
             WHERE dataset = '{}' AND slas_seq = 9 ORDER BY grp",
            d()
        ),
    )
    .await;
    assert_eq!(
        Value::from(rewritten),
        json!([
            ["2026-10-31", "r1", "Type", "A", 5, 0, 1, 31, 40, 1.75, 9],
            ["2026-10-31", "r1", "Type", "B", 1, 0, 2, 61, 70, 0.1235, 9],
        ])
    );
    // The evaluate's rows of that run are the ones it replaces.
    let replaced = rows(base, &superseded_queues(d(), 9).unwrap().sql).await;
    assert_eq!(Value::from(replaced), json!([[2]]));
}
