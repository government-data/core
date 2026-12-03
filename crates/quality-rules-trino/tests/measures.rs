//! `dimension_values`' rows (decision 0095): the statements' shape and
//! limits, and on Trino (tier A, when `QD_TRINO_URL` is set) every formula
//! of the guide on a hand-computed synthetic set. Synthetic values only.

mod trino;

use quality_rules_compile::{compile_measures, FieldType, Schema};
use quality_rules_sql::{Cut, Table, Tables};
use quality_rules_trino::{dimension_values, MEASURES_PER_STATEMENT, REPEATS_PER_STATEMENT};
use serde_json::Value;

fn schema() -> Schema {
    let mut s = Schema::default();
    for (name, t) in [
        ("Doc", FieldType::Text),
        ("Name", FieldType::Text),
        ("Phone", FieldType::Text),
        ("Email", FieldType::Email),
        ("Born", FieldType::Date),
        ("Income", FieldType::Number),
        ("Expenses", FieldType::Number),
        ("Salary", FieldType::Number),
        ("Updated", FieldType::Date),
        ("Risk", FieldType::Text),
    ] {
        s.fields.insert(name.into(), t);
    }
    s.updated = Some("Updated".into());
    s
}

const GLOBALS: &str = r#"dataset: clients
references:
  ledger: { dataset: ledger, key: Id }
measures:
  completeness: [Doc]
  validity:
    Doc: document
    Name: name
    Phone: phone
    Email: email
    Born: { date: { min: "1900-01-01" } }
    Income: financial
  uniqueness:
    Doc: {}
  accuracy:
    - { income: Income, expenses: Expenses }
  consistency:
    Income: { b: Salary }
    Expenses: { b: { reference: ledger.Total } }
  timeliness:
    fields: [Email]
    profile: Risk
    days: { HIGH: 10 }
"#;

fn cut() -> Cut {
    Cut::parse("2026-10-31").unwrap()
}

fn tables() -> Tables {
    let mut t = Tables::new();
    t.insert(
        "ledger".into(),
        Table {
            path: vec!["lake".into(), "s".into(), "ledger".into()],
            filter: None,
            pinned: Some("(VALUES (DOUBLE '30'), (DOUBLE '10')) l(\"Total\")".into()),
        },
    );
    t
}

fn statements(from: &str, active: Option<&str>) -> Vec<String> {
    let (m, p) = compile_measures(&quality_rules_model::parse(GLOBALS).unwrap(), &schema());
    assert_eq!(p, []);
    dimension_values(from, &m, &tables(), &cut(), active)
        .unwrap()
        .into_iter()
        .map(|s| s.sql)
        .collect()
}

#[test]
fn rows_repeats_and_each_source_of_sums_are_statements_of_their_own() {
    let sql = statements("t", None);
    assert_eq!(
        sql.len(),
        4,
        "rows, repeats, same records' sums, the ledger"
    );
    assert!(
        sql.iter().all(|s| !s.contains("CAST(? AS DATE)")),
        "nothing to bind"
    );
    assert!(sql[0].contains("DATE '2026-10-31'"), "the cut, written in");
    assert!(sql[1].contains("count(DISTINCT CASE WHEN \"h0\" THEN \"v0\" END)"));
    assert!(sql[3].contains("FROM (VALUES (DOUBLE '30')"));
    for s in &sql {
        assert!(s.contains("CROSS JOIN UNNEST(ARRAY["), "{s}");
        assert!(!s.contains("ROW("), "no one row per measure");
    }
}

#[test]
fn many_measures_are_split_into_bounded_statements() {
    let mut yaml = "dataset: wide\nmeasures:\n  completeness: [".to_string();
    let n = MEASURES_PER_STATEMENT + 3;
    let names: Vec<String> = (0..n).map(|i| format!("F{i}")).collect();
    yaml.push_str(&names.join(", "));
    yaml.push_str("]\n  uniqueness:\n");
    let mut s = Schema::default();
    for name in &names {
        s.fields.insert(name.clone(), FieldType::Text);
    }
    for name in names.iter().take(REPEATS_PER_STATEMENT + 1) {
        yaml.push_str(&format!("    {name}: {{}}\n"));
    }
    let (m, p) = compile_measures(&quality_rules_model::parse(&yaml).unwrap(), &s);
    assert_eq!(p, []);
    let sql = dimension_values("t", &m, &Tables::new(), &cut(), None).unwrap();
    assert_eq!(sql.len(), 4, "two of rows, two of repeats");
    assert_eq!(
        sql[1].sql.matches("count(*) FILTER (WHERE \"c").count(),
        3 * 2
    );
    assert_eq!(sql[3].sql.matches("count(DISTINCT").count(), 1);
    assert!(dimension_values("t", &[], &Tables::new(), &cut(), None)
        .unwrap()
        .is_empty());
    let active = dimension_values("t", &m, &Tables::new(), &cut(), Some("\"F0\" = 'A'")).unwrap();
    assert_eq!(
        active.len(),
        2 + 3,
        "two of rows, three of repeats, two keys a statement"
    );
    assert_eq!(active[2].sql.matches("count(DISTINCT").count(), 4);
}

#[test]
fn the_active_records_are_counted_beside_every_record() {
    let sql = statements("t", Some("\"Risk\" = 'HIGH'"));
    assert_eq!(sql.len(), 4);
    for s in &sql {
        assert!(
            s.contains("coalesce(\"Risk\" = 'HIGH', false) AS \"__act\""),
            "{s}"
        );
        assert!(
            s.contains("u.sum_b_active, CASE WHEN u.n_active = 0 THEN NULL"),
            "{s}"
        );
    }
    assert!(sql[0].contains("count(*) FILTER (WHERE \"c0\" AND \"h0\" AND \"__act\") AS x0a"));
    assert!(sql[1].contains("count(DISTINCT CASE WHEN \"h0\" AND \"__act\" THEN \"v0\" END)"));
    assert!(sql[3].contains("AS a0a"), "set A over the active records");
    let none = statements("t", None);
    assert!(none.iter().all(|s| !s.contains("__act")));
    assert!(none[0].contains("ARRAY[n0, "), "the same counts twice");
}

/// Six records: every kind's hit, an empty value of each, a repeated and
/// an empty document, income below expenses, a late and an empty date.
const FROM: &str = "(VALUES \
    ('A 1', 'Ana',  '3001234567', 'a@b.co', DATE '1980-01-01', DOUBLE '10', DOUBLE '5', DOUBLE '10', DATE '2026-10-01', 'HIGH'), \
    ('B1',  'B#',   '300',        'bad',    DATE '1850-01-01', DOUBLE '0',  DOUBLE '5', DOUBLE '0',  DATE '2026-01-01', 'HIGH'), \
    ('B1',  'Cé',   ' 3001234567 ','c@d.ef', DATE '2027-01-01', DOUBLE '5',  DOUBLE '9', DOUBLE '5',  DATE '2026-01-01', 'LOW'), \
    ('',    '',     '',           '',       CAST(NULL AS DATE), CAST(NULL AS DOUBLE), DOUBLE '0', DOUBLE '0', CAST(NULL AS DATE), ''), \
    (CAST(NULL AS VARCHAR), 'D.-''E', '1234567890', 'x@y.z', DATE '1990-05-05', DOUBLE '1', DOUBLE '1', DOUBLE '1', DATE '2026-10-30', 'HIGH'), \
    ('C3',  'F G',  '12345678901','q@r',    DATE '1900-01-01', DOUBLE '4', DOUBLE '0', DOUBLE '4', DATE '2026-09-01', 'HIGH') \
    ) t(\"Doc\", \"Name\", \"Phone\", \"Email\", \"Born\", \"Income\", \"Expenses\", \"Salary\", \"Updated\", \"Risk\")";

/// A row as text: names, counts, sums and the value to six places.
fn line(row: &[Value]) -> String {
    let cell = |v: &Value| match v {
        Value::Null => "-".to_string(),
        Value::Number(n) if n.is_f64() => format!("{:.6}", n.as_f64().unwrap()),
        Value::String(t) => t.clone(),
        other => other.to_string(),
    };
    row.iter().map(cell).collect::<Vec<_>>().join("|")
}

#[tokio::test]
async fn every_formula_of_the_guide_on_trino() {
    let Some(base) = trino::url() else { return };
    let mut got = Vec::new();
    for sql in statements(FROM, None) {
        for row in trino::rows(&base, &sql).await {
            got.push(line(&row));
        }
    }
    got.sort();
    // Zeros: income rows 2 and 4 (empty as zero), expenses 4 and 6; income
    // below expenses: rows 2 and 3. Duplicates: one 'B1' after its first.
    // Late: rows 2 (303 days, HIGH allows 10 + 30), 4 (no date) and 6.
    let mut expected = vec![
        "Born|validity|date|6|3|-|-|-|0.500000|false",
        "Doc|completeness|-|6|2|-|-|-|0.333333|true",
        "Doc|uniqueness|-|6|1|-|-|-|0.833333|false",
        "Doc|validity|document|6|3|-|-|-|0.500000|false",
        "Email|timeliness|-|6|3|-|-|-|0.500000|false",
        "Email|validity|email|6|3|-|-|-|0.500000|false",
        "Expenses|accuracy|expenses|6|2|2|-|-|0.666667|false",
        "Expenses|consistency|-|6|-|-|20.000000|40.000000|0.000000|false",
        "Income|accuracy|income|6|2|2|-|-|0.666667|false",
        "Income|consistency|-|6|-|-|20.000000|20.000000|1.000000|false",
        "Income|validity|financial|6|1|-|-|-|0.833333|false",
        "Name|validity|name|6|2|-|-|-|0.666667|false",
        "Phone|validity|phone|6|3|-|-|-|0.500000|false",
    ];
    expected.sort_unstable();
    // Without an `active` field the active records are every record.
    let expected: Vec<String> = expected
        .into_iter()
        .map(|e| {
            let c: Vec<&str> = e.split('|').collect();
            format!("{e}|{}", c[3..9].join("|"))
        })
        .collect();
    assert_eq!(got, expected);
}

#[tokio::test]
async fn the_active_records_values_on_trino() {
    let Some(base) = trino::url() else { return };
    let mut got = Vec::new();
    for sql in statements(FROM, Some("\"Risk\" = 'HIGH'")) {
        for row in trino::rows(&base, &sql).await {
            got.push(format!("{}|{}", line(&row[10..]), line(&row[..2])));
        }
    }
    got.sort();
    // Active: rows 1, 2, 5 and 6. Empty: row 5's document; no 'B1' after
    // its first among them; a space or none in row 1's and 5's document;
    // zeros: income row 2, expenses row 6; income below expenses: row 2;
    // late: rows 2 and 6. Set A: income 15 against salary 15, expenses 11
    // against the ledger's whole 40.
    let mut expected = vec![
        "4|1|-|-|-|0.750000|Born|validity",
        "4|1|-|-|-|0.250000|Doc|completeness",
        "4|0|-|-|-|1.000000|Doc|uniqueness",
        "4|2|-|-|-|0.500000|Doc|validity",
        "4|2|-|-|-|0.500000|Email|timeliness",
        "4|2|-|-|-|0.500000|Email|validity",
        "4|1|1|-|-|0.750000|Expenses|accuracy",
        "4|-|-|11.000000|40.000000|0.000000|Expenses|consistency",
        "4|1|1|-|-|0.750000|Income|accuracy",
        "4|-|-|15.000000|15.000000|1.000000|Income|consistency",
        "4|0|-|-|-|1.000000|Income|validity",
        "4|1|-|-|-|0.750000|Name|validity",
        "4|2|-|-|-|0.500000|Phone|validity",
    ];
    expected.sort_unstable();
    assert_eq!(got, expected);
}
