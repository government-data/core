//! A release checked whole: its shape, its mappings, its rules linted and
//! compiled with the release's and `main`'s mappings.

use super::*;

const PEOPLE: &str = "dataset: people\nsource: people\nfrom: { source: crm, table: dbo.people }\n\
key: [Id]\nfields:\n  Id: { column: id, type: text }\n  Kind: { column: kind, type: text }\n";
const ADVISORS: &str =
    "dataset: advisors\nsource: advisors\nfrom: { source: hr, table: dbo.advisors }\n\
key: [Code]\nfields:\n  Code: { column: code, type: text }\n";
const KIND: &str = r#"dataset: people
rules:
  - id: K-01
    field: Kind
    check: domain
    in: { list: kinds }
    severity: major
    cause: capture
    alert: Unknown kind
"#;
const GLOBALS: &str = "dataset: people\nlists:\n  kinds: [\"A\", \"B\"]\n";

fn submission(datasets: Vec<DatasetIn>) -> Submission {
    Submission {
        version: "0.3.0".into(),
        source_tag: "v0.3.0".into(),
        source_commit: "ab".repeat(20),
        repository: "example-org/example-config".into(),
        sha256: "c".repeat(64),
        operator: "operator".into(),
        dry_run: false,
        datasets,
        sources: Vec::new(),
    }
}

fn dataset(name: &str, mapping: &str, rules: &[(&str, &str)]) -> DatasetIn {
    DatasetIn {
        dataset: name.into(),
        mapping: mapping.into(),
        rules: rules
            .iter()
            .map(|(f, y)| RulesIn {
                file: (*f).into(),
                yaml: (*y).into(),
            })
            .collect(),
    }
}

fn people() -> DatasetIn {
    dataset(
        "people",
        PEOPLE,
        &[("reglas_globales.yaml", GLOBALS), ("Kind.yaml", KIND)],
    )
}

#[test]
fn a_whole_release_compiles_with_its_global_rules() {
    let s = submission(vec![people(), dataset("advisors", ADVISORS, &[])]);
    check_shape(&s, "0.3.0").unwrap();
    check_compiles(&s, &[]).unwrap();
    assert_eq!(sources(&s), ["crm", "hr"]);
}

#[test]
fn a_rule_that_does_not_check_is_named_with_its_file_and_reason() {
    let s = submission(vec![dataset("people", PEOPLE, &[("Kind.yaml", KIND)])]);
    let r = check_compiles(&s, &[]).unwrap_err();
    // An unknown list: the lint names it first, as a save would.
    assert_eq!(r.reason, "people/Kind.yaml: lint");
}

#[test]
fn a_mapping_of_another_dataset_or_unreadable_is_refused() {
    let s = submission(vec![dataset("people", ADVISORS, &[])]);
    assert_eq!(
        check_compiles(&s, &[]).unwrap_err().reason,
        "people/mapping: other_dataset"
    );
    let s = submission(vec![dataset("people", "dataset: [", &[])]);
    assert_eq!(
        check_compiles(&s, &[]).unwrap_err().reason,
        "people/mapping: unreadable"
    );
    let wrong = KIND.replace("dataset: people", "dataset: advisors");
    let s = submission(vec![dataset("people", PEOPLE, &[("Kind.yaml", &wrong)])]);
    assert_eq!(
        check_compiles(&s, &[]).unwrap_err().reason,
        "people/Kind.yaml: other_dataset"
    );
}

#[test]
fn the_shape_is_checked_first() {
    let s = submission(vec![people()]);
    assert!(
        check_shape(&s, "0.3.1").is_err(),
        "the path's version is the body's"
    );
    let mut t = submission(vec![people()]);
    t.source_tag = "0.3.0".into();
    assert!(check_shape(&t, "0.3.0")
        .unwrap_err()
        .reason
        .contains("source_tag"));
    let twice = submission(vec![people(), people()]);
    assert!(check_shape(&twice, "0.3.0").is_err());
    let bad = submission(vec![dataset("people", PEOPLE, &[("../x.yaml", KIND)])]);
    assert!(check_shape(&bad, "0.3.0").is_err());
    assert!(check_shape(&submission(vec![]), "0.3.0").is_err());
}

#[test]
fn versions_are_semantic_names() {
    for ok in ["0.1.0", "1.2.3-rc.1", "10.0.0+b1"] {
        assert!(valid_version(ok), "{ok}");
    }
    for bad in ["", "v0.1.0", "0.1", "0.1.0;drop", "a.b.c", "0.1.0'"] {
        assert!(!valid_version(bad), "{bad}");
    }
}

fn source(name: &str, yaml: &str) -> SourceIn {
    SourceIn {
        name: name.into(),
        yaml: yaml.into(),
    }
}

#[test]
fn a_source_is_declared_without_its_secrets() {
    let d = declare(&source(
        "core_db",
        "driver: sqlserver\nfields:\n  database: core\n  port: 1433\n  trust_server_certificate: true\n",
    ))
    .unwrap();
    assert_eq!(d.driver, "sqlserver");
    assert_eq!(d.fields["port"], "1433");
    assert_eq!(d.fields["trust_server_certificate"], "true");
    assert!(!d.fields.contains_key("host"), "left for the administrator");
}

#[test]
fn a_declaration_with_a_secret_or_an_unknown_driver_is_refused() {
    let secret = declare(&source("crm", "driver: postgres\nfields:\n  password: x\n")).unwrap_err();
    assert!(secret.contains("password: a secret"), "{secret}");
    let driver = declare(&source("crm", "driver: db2\n")).unwrap_err();
    assert!(driver.contains("unknown"), "{driver}");
    let port = declare(&source("crm", "driver: mysql\nfields:\n  port: 0\n")).unwrap_err();
    assert!(port.contains("port: not a value"), "{port}");
    assert!(declare(&source("Bad-Name", "driver: mysql\n")).is_err());
    assert!(declare(&source("crm", "driver: mysql\nhost: x\n")).is_err());
}

#[test]
fn a_release_declaring_a_source_twice_or_badly_is_refused() {
    let mut s = submission(vec![dataset("people", PEOPLE, &[])]);
    s.sources = vec![source("crm", "driver: postgres\n")];
    assert!(check_shape(&s, "0.3.0").is_ok());
    s.sources.push(source("crm", "driver: postgres\n"));
    assert!(check_shape(&s, "0.3.0")
        .unwrap_err()
        .reason
        .contains("twice"));
    s.sources = vec![source("crm", "driver: postgres\nfields:\n  user: u\n")];
    assert!(check_shape(&s, "0.3.0").is_err());
}
