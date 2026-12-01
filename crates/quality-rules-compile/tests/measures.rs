//! The measures compiled to trees (decision 0095). Synthetic fields.

use quality_rules_compile::{compile_measures, Counted, FieldType, Schema};
use quality_rules_model::{parse, Dimension};
use quality_rules_tree::{Expr, Function, Literal};

fn schema() -> Schema {
    let mut s = Schema::default();
    for (name, t) in [
        ("Document", FieldType::Text),
        ("Income", FieldType::Number),
        ("Expenses", FieldType::Number),
        ("Updated", FieldType::Date),
        ("Risk", FieldType::Text),
    ] {
        s.fields.insert(name.into(), t);
    }
    s.updated = Some("Updated".into());
    s
}

const GLOBALS: &str = r#"dataset: clients
populations:
  people: Risk <> 'X'
measures:
  completeness: { Document: { population: people } }
  validity:
    Document: document
  uniqueness:
    Document: {}
  accuracy:
    - { income: Income, expenses: Expenses }
  consistency:
    Income: { b: Expenses }
  timeliness:
    fields: [Document]
"#;

#[test]
fn each_dimension_gives_its_measures_in_order() {
    let (measures, problems) = compile_measures(&parse(GLOBALS).unwrap(), &schema());
    assert_eq!(problems, []);
    let seen: Vec<(&str, Dimension, Option<&str>)> = measures
        .iter()
        .map(|m| (m.field.as_str(), m.dimension, m.kind))
        .collect();
    assert_eq!(
        seen,
        [
            ("Document", Dimension::Completeness, None),
            ("Document", Dimension::Validity, Some("document")),
            ("Document", Dimension::Uniqueness, None),
            ("Income", Dimension::Accuracy, Some("income")),
            ("Expenses", Dimension::Accuracy, Some("expenses")),
            ("Income", Dimension::Consistency, None),
            ("Document", Dimension::Timeliness, None),
        ]
    );
    assert!(measures[0].lower_better());
    assert!(measures[1..].iter().all(|m| !m.lower_better()));
    // Completeness counts in its population only; the others everywhere.
    assert_ne!(measures[0].counts, Expr::Literal(Literal::Boolean(true)));
    assert_eq!(measures[1].counts, Expr::Literal(Literal::Boolean(true)));
}

#[test]
fn accuracy_shares_income_below_expenses() {
    let (m, _) = compile_measures(&parse(GLOBALS).unwrap(), &schema());
    let (Counted::Rows { hits_2: a, .. }, Counted::Rows { hits_2: b, .. }) =
        (&m[3].what, &m[4].what)
    else {
        panic!("rows");
    };
    assert!(a.is_some());
    assert_eq!(a, b);
}

#[test]
fn timeliness_reads_the_mapping_update_date_and_the_default_days() {
    let (m, _) = compile_measures(&parse(GLOBALS).unwrap(), &schema());
    let Counted::Rows { hits, .. } = &m[6].what else {
        panic!("rows");
    };
    let text = format!("{hits:?}");
    assert!(text.contains("Field(\"Updated\")"), "{text}");
    assert!(text.contains("Number(\"365\")"), "{text}");
    assert!(text.contains("Number(\"30\")"), "{text}");
    assert!(hits.walk().iter().any(|n| matches!(
        n,
        Expr::Call {
            function: Function::DaysSince,
            ..
        }
    )));
}

#[test]
fn no_measures_compile_to_none() {
    let (m, p) = compile_measures(&parse("dataset: d\n").unwrap(), &schema());
    assert!(m.is_empty() && p.is_empty());
}
