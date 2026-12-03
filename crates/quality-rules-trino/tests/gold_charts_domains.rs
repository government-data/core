//! The checked e-mail domains' chart on Trino (tier A, when `QD_TRINO_URL`
//! is set; `lake` is a memory catalog): on hand-made records and checked
//! domains, the rows counted by hand. Synthetic names only: every domain
//! is under the reserved `.test`, new per run (the memory catalog keeps
//! earlier runs' rows while its Trino lives).

mod trino;

use quality_rules_compile::{compile, Compiled, FieldType, Schema};
use quality_rules_trino::{
    domains_install, email_domains_chart, insert, install, Cut, Run, DETAILS, GOLD,
};
use serde_json::{json, Value};
use trino::{rows, url};

fn n() -> &'static str {
    static N: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    N.get_or_init(|| {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        t.as_nanos().to_string()
    })
}

fn rules() -> Vec<Compiled> {
    let mut schema = Schema::default();
    schema.fields.insert("Email".into(), FieldType::Text);
    let yaml = "dataset: clients\nrules:\n  - { id: E, field: Email, check: domain_resolves }\n";
    let (compiled, problems) = compile(&quality_rules_model::parse(yaml).unwrap(), &schema);
    assert!(problems.is_empty(), "{problems:?}");
    compiled
}

async fn fixture(base: &str) -> String {
    let n = n();
    for s in domains_install().unwrap() {
        rows(base, &s.sql).await;
    }
    rows(base, &format!("CREATE SCHEMA IF NOT EXISTS {GOLD}")).await;
    let ddl = install()
        .into_iter()
        .find(|s| s.sql.contains("\"chart_email_domains\" ("))
        .unwrap()
        .sql;
    rows(base, ddl.split(" WITH (partitioning").next().unwrap()).await;
    rows(base, "CREATE SCHEMA IF NOT EXISTS lake.tier_a").await;
    let records = format!("lake.tier_a.\"clients_{n}\"");
    rows(base, &format!("CREATE TABLE {records} (\"Email\" VARCHAR)")).await;
    // big: 5 + 1 written otherwise (fails); fine: 5 (resolves); tiny 2 and
    // wee 1 (fail, grouped); odd 1 (not checked: unknown, grouped); one
    // without a domain; two empty and a NULL, which the rule skips.
    let mut values: Vec<String> = Vec::new();
    for i in 0..5 {
        values.push(format!("'a{i}@big-{n}.test'"));
        values.push(format!("'b{i}@fine-{n}.test'"));
    }
    values.push(format!("' C@BIG-{n}.TEST '"));
    values.extend([
        format!("'x@tiny-{n}.test'"),
        format!("'y@tiny-{n}.test'"),
        format!("'z@wee-{n}.test'"),
        format!("'w@odd-{n}.test'"),
    ]);
    values.extend(["'no-at-sign'", "''", "''", "NULL"].map(String::from));
    let values: Vec<String> = values.into_iter().map(|v| format!("({v})")).collect();
    rows(
        base,
        &format!("INSERT INTO {records} VALUES {}", values.join(", ")),
    )
    .await;
    // The checked domains, big twice (an earlier row, as a first buggy run
    // left on dev).
    rows(
        base,
        &format!(
            "INSERT INTO lake.quality_ref.email_domains VALUES \
             ('big-{n}.test', FALSE, 'nxdomain', current_timestamp - INTERVAL '1' DAY), \
             ('big-{n}.test', FALSE, 'null_mx', current_timestamp), \
             ('fine-{n}.test', TRUE, 'mx', current_timestamp), \
             ('tiny-{n}.test', FALSE, 'nxdomain', current_timestamp), \
             ('wee-{n}.test', FALSE, 'nxdomain', current_timestamp)"
        ),
    )
    .await;
    records
}

#[tokio::test]
async fn the_email_domains_chart_counts_the_evaluated_records_and_groups_the_small_domains() {
    let Some(base) = url() else { return };
    let records = fixture(&base).await;
    let n = n();
    let cut = Cut::parse("2026-10-31").unwrap();
    let dataset = format!("domains_{n}");
    let run = Run {
        dataset: &dataset,
        cut: &cut,
        run_id: "r1",
        run_seq: 1,
    };
    let compiled = rules();
    let refs: Vec<&Compiled> = compiled.iter().collect();
    let body = email_domains_chart(&records, &refs, &Default::default(), &cut)
        .unwrap()
        .unwrap();
    let t = DETAILS
        .iter()
        .find(|t| t.name == "chart_email_domains")
        .unwrap();
    rows(&base, &insert(t, &run, &body).unwrap().sql).await;
    let got = rows(
        &base,
        &format!(
            "SELECT field, domain, state, reason, records, domains, grouped \
             FROM {GOLD}.\"chart_email_domains\" WHERE dataset = '{dataset}' \
             ORDER BY grouped, state, domain"
        ),
    )
    .await;
    let big = format!("big-{n}.test");
    let fine = format!("fine-{n}.test");
    assert_eq!(
        Value::from(got),
        json!([
            ["Email", big, "does_not_resolve", "null_mx", 6, 1, false],
            ["Email", null, "no_domain", null, 1, 0, false],
            ["Email", fine, "resolves", "mx", 5, 1, false],
            ["Email", null, "does_not_resolve", null, 3, 2, true],
            ["Email", null, "unknown", null, 1, 1, true],
        ])
    );
}
