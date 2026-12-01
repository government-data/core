//! The `measures:` section of a table's global rules (decision 0095).
//! Synthetic fields.

use quality_rules_model::{parse, FieldList, SetB, ValidityKind, DEFAULT_DAYS};

const GLOBALS: &str = r#"dataset: clients
measures:
  completeness: [Document, Email]
  validity:
    Document: document
    Name: name
    Mobile: { kind: phone, population: individuals }
    Email: email
    Born: { date: { min: "1900-01-01", max: ":cut" } }
    Income: financial
  uniqueness:
    Document: {}
    Email: { normalize: true }
    Pair: { key: [Kind, Document] }
  accuracy:
    - { income: Income, expenses: Expenses }
  consistency:
    Income: { b: Salary + Other }
    Equity: { b: { reference: statements.Equity } }
  timeliness:
    fields: [Email, Mobile]
    date: Updated
    dates: { Email: EmailUpdated }
    profile: Risk
    days: { HIGH: 365, 2: 730 }
    default_days: 1095
"#;

#[test]
fn every_dimension_reads_with_its_parameters() {
    let file = parse(GLOBALS).unwrap();
    let m = file.measures.expect("measures").value;
    let completeness = m.completeness.unwrap();
    let names: Vec<&str> = completeness.value.entries().iter().map(|e| e.0).collect();
    assert_eq!(names, ["Document", "Email"]);
    assert_eq!(completeness.value.entries()[1].1.line, 3);

    let kinds: Vec<(&str, ValidityKind)> = m
        .validity
        .iter()
        .map(|(f, v)| (f.as_str(), v.value.kind))
        .collect();
    assert_eq!(
        kinds,
        [
            ("Born", ValidityKind::Date),
            ("Document", ValidityKind::Document),
            ("Email", ValidityKind::Email),
            ("Income", ValidityKind::Financial),
            ("Mobile", ValidityKind::Phone),
            ("Name", ValidityKind::Name),
        ]
    );
    let born = &m.validity["Born"].value;
    assert_eq!(born.min.as_ref().unwrap().value.0, "1900-01-01");
    assert_eq!(born.max.as_ref().unwrap().value.0, ":cut");
    let mobile = &m.validity["Mobile"].value;
    assert_eq!(
        mobile.scope.population.as_ref().unwrap().value,
        "individuals"
    );
    assert_eq!(m.validity["Mobile"].at.line, 7);

    assert_eq!(m.uniqueness.len(), 3);
    assert!(
        m.uniqueness["Email"]
            .value
            .normalize
            .as_ref()
            .unwrap()
            .value
    );
    assert_eq!(
        m.uniqueness["Pair"]
            .value
            .key
            .as_ref()
            .unwrap()
            .value
            .names(),
        ["Kind", "Document"]
    );

    assert_eq!(m.accuracy[0].value.income.value, "Income");
    assert_eq!(m.accuracy[0].value.expenses.value, "Expenses");

    assert_eq!(
        m.consistency["Income"].value.b.value,
        SetB::Expression("Salary + Other".into())
    );
    assert_eq!(
        m.consistency["Equity"].value.b.value,
        SetB::Reference {
            reference: "statements.Equity".into()
        }
    );

    let t = m.timeliness.unwrap().value;
    assert_eq!(t.fields.len(), 2);
    assert_eq!(t.dates["Email"].value, "EmailUpdated");
    assert_eq!(t.days["HIGH"].value, 365);
    assert_eq!(t.days["2"].value, 730, "a profile written as a number");
    assert_eq!(t.default_days.unwrap().value, 1095);
    assert_eq!(DEFAULT_DAYS, 365);
}

#[test]
fn completeness_takes_a_scope_per_field() {
    let yaml = "dataset: d\nmeasures:\n  completeness:\n    Representative: { population: companies }\n    Document: {}\n";
    let m = parse(yaml).unwrap().measures.unwrap().value;
    let FieldList::Scoped(map) = m.completeness.unwrap().value else {
        panic!("a map");
    };
    assert_eq!(
        map["Representative"]
            .value
            .population
            .as_ref()
            .unwrap()
            .value,
        "companies"
    );
    assert!(map["Document"].value.population.is_none());
}

#[test]
fn a_wrong_shape_is_refused_with_its_place() {
    for (yaml, line) in [
        ("dataset: d\nmeasures:\n  validity:\n    A: passport\n", 4),
        (
            "dataset: d\nmeasures:\n  validity:\n    A: { kind: date, date: {} }\n",
            4,
        ),
        (
            "dataset: d\nmeasures:\n  validity:\n    A: { size: 3 }\n",
            4,
        ),
        ("dataset: d\nmeasures:\n  freshness: [A]\n", 3),
        (
            "dataset: d\nmeasures:\n  consistency:\n    A: { b: { table: x } }\n",
            4,
        ),
        (
            "dataset: d\nmeasures:\n  timeliness: { fields: [A], days: { X: soon } }\n",
            3,
        ),
    ] {
        let e = parse(yaml).expect_err(yaml);
        assert_eq!(e.at.map(|a| a.line), Some(line), "{yaml}: {e}");
    }
}

#[test]
fn the_json_schema_names_the_measures() {
    let schema = serde_json::to_string(&quality_rules_model::json_schema()).unwrap();
    for key in [
        "measures",
        "completeness",
        "timeliness",
        "default_days",
        "financial",
    ] {
        assert!(schema.contains(key), "{key}");
    }
}
