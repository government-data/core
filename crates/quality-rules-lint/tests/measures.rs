//! The measures of the global rules linted (decision 0095): each finding
//! at its place, and measures in a field's file refused. Synthetic fields.

use quality_rules_compile::{FieldType, Schema};
use quality_rules_lint::{lint_globals, lint_with, Code};

fn schema() -> Schema {
    let mut s = Schema::default();
    for (name, t) in [
        ("Document", FieldType::Text),
        ("Email", FieldType::Email),
        ("Income", FieldType::Number),
        ("Expenses", FieldType::Number),
        ("Born", FieldType::Date),
        ("Updated", FieldType::Date),
        ("Risk", FieldType::Text),
    ] {
        s.fields.insert(name.into(), t);
    }
    s
}

fn codes(yaml: &str) -> Vec<(Code, u64)> {
    lint_globals(yaml, &schema())
        .findings
        .iter()
        .map(|f| (f.code, f.at.map_or(0, |a| a.line)))
        .collect()
}

#[test]
fn measures_that_compile_have_no_finding() {
    let yaml = r#"dataset: clients
populations:
  people: Risk <> 'X'
measures:
  completeness: [Document, Email]
  validity:
    Document: document
    Email: { kind: email, population: people }
    Born: { date: { min: "1900-01-01" } }
    Income: financial
  uniqueness:
    Document: {}
  accuracy:
    - { income: Income, expenses: Expenses }
  consistency:
    Income: { b: Expenses * 2 }
  timeliness:
    fields: [Email]
    date: Updated
    profile: Risk
    days: { HIGH: 180 }
"#;
    assert_eq!(codes(yaml), []);
}

#[test]
fn each_problem_is_a_finding_at_its_place() {
    let yaml = r#"dataset: clients
measures:
  completeness: [Documento, Email, Email]
  validity:
    Document: date
    Born: { date: { max: ":cut" } }
    Email: { kind: phone, population: nobody }
  accuracy:
    - { income: Document, expenses: Expenses }
  consistency:
    Income: { b: { reference: ledger.Income } }
  timeliness:
    fields: [Email]
    days: { HIGH: 180 }
"#;
    let mut found = codes(yaml);
    found.sort();
    let mut expected = vec![
        (Code::UnknownField, 3),
        (Code::MeasuredTwice, 3),
        (Code::BadValue, 5),
        (Code::Missing, 6),
        (Code::UnknownName, 7),
        (Code::BadValue, 9),
        (Code::UnknownName, 11),
        (Code::Missing, 13),
    ];
    expected.sort();
    assert_eq!(found, expected);
}

#[test]
fn measures_go_only_in_the_global_rules() {
    let yaml = "dataset: clients\nmeasures:\n  completeness: [Document]\n";
    let found: Vec<Code> = lint_with(yaml, &schema(), None)
        .findings
        .iter()
        .map(|f| f.code)
        .collect();
    assert_eq!(found, [Code::MeasuresOutsideGlobals]);
    assert_eq!(codes(yaml), []);
}
