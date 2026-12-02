//! The entity, recency and profiling charts' rows on Trino (tier A, when
//! `QD_TRINO_URL` is set; `lake` is a memory catalog): on hand-made gold
//! rows, the rows the PostgreSQL forms (`crates/quality/charts/`) give for
//! the same rows. Synthetic names and keyed hashes only.

mod trino;

use quality_rules_trino::{
    band_transitions, bands_by_segment, icd_distribution, insert, install, profiling,
    update_recency, Cut, Run, Statement, DETAILS, GOLD,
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
        format!("entities_{}", t.as_nanos())
    })
}

async fn create(base: &str) {
    rows(base, &format!("CREATE SCHEMA IF NOT EXISTS {GOLD}")).await;
    for t in [
        "run_summary",
        "field_quality",
        "entity_icd",
        "chart_icd_distribution",
        "chart_bands_by_segment",
        "chart_band_transitions",
        "chart_update_recency",
        "chart_profiling",
    ] {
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
    for sql in [
        // The previous cut's current run (p1), an earlier attempt of it
        // (p0) and a retracted cut after it (its tombstone).
        format!(
            "INSERT INTO {GOLD}.\"run_summary\" (dataset, cut, run_id, run_seq, records) VALUES \
             ('{d}', DATE '2026-09-30', 'p1', 2, 4), ('{d}', DATE '2026-09-30', 'p0', 1, 4), \
             ('{d}', DATE '2026-10-15', 't', 3, NULL)"
        ),
        format!(
            "INSERT INTO {GOLD}.\"entity_icd\" (dataset, cut, run_id, entity, icd, band, segment) \
             VALUES ('{d}', DATE '2026-10-31', 'r1', 'h1', 0.96e0, 'high', 'A'), \
             ('{d}', DATE '2026-10-31', 'r1', 'h2', 0.8e0, 'medium', 'A'), \
             ('{d}', DATE '2026-10-31', 'r1', 'h3', 1.0e0, 'high', 'B'), \
             ('{d}', DATE '2026-10-31', 'r1', 'h4', 0.12e0, 'low', 'B'), \
             ('{d}', DATE '2026-09-30', 'p1', 'h1', 0.8e0, 'medium', 'A'), \
             ('{d}', DATE '2026-09-30', 'p1', 'h2', 0.85e0, 'medium', 'A'), \
             ('{d}', DATE '2026-09-30', 'p0', 'h3', 0.1e0, 'low', 'B')"
        ),
        format!(
            "INSERT INTO {GOLD}.\"field_quality\" (dataset, cut, run_id, field, empty, \
             distinct_values, pattern, pattern_count, floating, recency) VALUES \
             ('{d}', DATE '2026-10-31', 'r1', 'Updated', 1, 3, '9999-99-99', 2, NULL, \
             ARRAY[BIGINT '0', 1, 1, 0, 0, 1, 0]), \
             ('{d}', DATE '2026-10-31', 'r1', 'Note', 4, 0, NULL, 0, NULL, NULL)"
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
async fn the_entity_recency_and_profiling_charts_give_the_postgresql_forms_rows() {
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
    // Bins of 0.05 named by their start; an ICD of 1 counts in the last.
    let body = icd_distribution(&run).unwrap();
    let bins = chart(&base, "chart_icd_distribution", &run, body, "from_icd").await;
    assert_eq!(bins, json!([[0.1, 1], [0.8, 1], [0.95, 2]]));

    let body = bands_by_segment(&run).unwrap();
    let bands = chart(&base, "chart_bands_by_segment", &run, body, "segment").await;
    assert_eq!(bands, json!([["A", 1, 1, 0, 2], ["B", 1, 0, 1, 2]]));

    // From the previous cut's current run only (not its earlier attempt,
    // not the retracted cut after it), matched by the keyed hash.
    let body = band_transitions(&run).unwrap();
    let order = "from_band, to_band";
    let moves = chart(&base, "chart_band_transitions", &run, body, order).await;
    assert_eq!(
        moves,
        json!([["medium", "high", 1], ["medium", "medium", 1]])
    );

    // The updated field's bands b1 to b7, then the empty ones.
    let body = update_recency(&run).unwrap();
    let age = chart(&base, "chart_update_recency", &run, body, "position").await;
    let want: Vec<Value> = [0, 1, 1, 0, 0, 1, 0]
        .iter()
        .enumerate()
        .map(|(i, n)| json!([format!("b{}", i + 1), n, i + 1]))
        .chain([json!(["empty", 1, 99])])
        .collect();
    assert_eq!(age, Value::from(want));

    // Shares of the cut's records (4) and of the filled values.
    let silver = "UNNEST(sequence(1, 4)) AS t (x)";
    let body = profiling(&run, silver).unwrap();
    let profile = chart(&base, "chart_profiling", &run, body, "field").await;
    assert_eq!(
        profile,
        json!([
            ["Note", 4, 4, 1.0, 0, null, null, null],
            ["Updated", 4, 1, 0.25, 3, "9999-99-99", null, 0.6667],
        ])
    );
}
