//! A dataset's rules compiled as an evaluate compiles them (decisions 0045
//! and 0090): each file with the table's global rules
//! (`reglas_globales.yaml`), so its lists, derived fields, references and
//! named rules resolve, then compiled against the mapping's schema. One
//! check for every path that compiles rules (an evaluate, a rule's test,
//! an import, a draft's approval), so what one accepts the others accept.

use quality_rules::check::{compile, compile_measures, Compiled, Measure, ProblemKind, Schema};
use quality_rules::model::{with_globals, Position, RulesFile, Unmerged, GLOBAL_FILE};
use quality_rules::sql::Tables;

use crate::catalog::DatasetMapping;
use crate::job_inputs::{references, FactsError, Referenced};

/// The rules of a dataset compiled, and the tables their references read.
#[derive(Debug, Clone, Default)]
pub struct CompiledRules {
    pub rules: Vec<Compiled>,
    /// The quality dimensions' measures of the global rules (decision 0095).
    pub measures: Vec<Measure>,
    pub tables: Tables,
    /// Each reference's silver and its dataset, by name.
    pub referenced: Referenced,
}

/// The first thing that keeps a dataset's rules from compiling: its file,
/// its rule (if it is one rule's), where, and why. Names only: never a
/// value of the rules or of the data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uncompiled {
    pub file: String,
    pub rule: Option<String>,
    pub at: Option<Position>,
    /// A stable class (`unknown_list`, `missing_parameter`, …).
    pub reason: &'static str,
    /// The name the reason is about (a field, a list, a parameter), if any.
    pub name: Option<String>,
}

impl Uncompiled {
    fn of(file: &str, reason: &'static str) -> Self {
        Self {
            file: file.to_owned(),
            rule: None,
            at: None,
            reason,
            name: None,
        }
    }

    /// `file[: rule]: reason[ (name)]`, for a person or a log.
    pub fn describe(&self) -> String {
        let mut s = self.file.clone();
        if let Some(rule) = &self.rule {
            s.push_str(": ");
            s.push_str(rule);
        }
        if let Some(at) = self.at {
            s.push_str(&format!(" (line {})", at.line));
        }
        s.push_str(": ");
        s.push_str(self.reason);
        if let Some(name) = &self.name {
            s.push_str(&format!(" `{name}`"));
        }
        s
    }
}

/// The table's global rules among `files`, read; `Err` if they do not.
pub fn globals_of<'a>(
    files: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<Option<RulesFile>, Uncompiled> {
    for (file, yaml) in files {
        if file == GLOBAL_FILE {
            return quality_rules::parse(yaml)
                .map(Some)
                .map_err(|_| Uncompiled::of(file, "unreadable"));
        }
    }
    Ok(None)
}

/// `file` with the global rules, if there are: what does not merge (a name
/// declared twice, an unknown `extends`, rules in the global file) refuses.
pub fn merged(
    name: &str,
    file: &RulesFile,
    globals: Option<&RulesFile>,
) -> Result<RulesFile, Uncompiled> {
    let Some(globals) = globals else {
        return Ok(file.clone());
    };
    let (merged, unmerged) = with_globals(file, globals);
    match unmerged.into_iter().next() {
        None => Ok(merged),
        Some(u) => Err(unmerged_reason(name, u)),
    }
}

fn unmerged_reason(file: &str, u: Unmerged) -> Uncompiled {
    let (rule, at, reason, name) = match u {
        Unmerged::Twice { name, at, .. } => (None, Some(at), "declared_twice", Some(name)),
        Unmerged::UnknownNamed { rule, name, at } => {
            (Some(rule), Some(at), "unknown_named", Some(name))
        }
        Unmerged::RulesInGlobals { at } => (None, Some(at), "rules_in_globals", None),
    };
    Uncompiled {
        file: file.to_owned(),
        rule,
        at,
        reason,
        name,
    }
}

/// One file (not the global one) read, merged and compiled against
/// `schema`; its references resolved among `others` when given.
pub fn compile_file(
    name: &str,
    yaml: &str,
    schema: &Schema,
    globals: Option<&RulesFile>,
    others: Option<&[DatasetMapping]>,
    out: &mut CompiledRules,
) -> Result<RulesFile, Uncompiled> {
    let file = quality_rules::parse(yaml).map_err(|e| Uncompiled {
        at: e.at,
        ..Uncompiled::of(name, "unreadable")
    })?;
    let file = merged(name, &file, globals)?;
    if let Some(others) = others {
        references(&file, others, &mut out.tables, &mut out.referenced).map_err(|e| {
            let reason = match e {
                FactsError::Refused(class) => class,
                FactsError::Failed(_) => "internal",
            };
            Uncompiled::of(name, reason)
        })?;
    }
    let (compiled, problems) = compile(&file, schema);
    if let Some(p) = problems.into_iter().next() {
        let (reason, what) = problem_reason(p.kind);
        return Err(Uncompiled {
            file: name.to_owned(),
            rule: Some(p.rule),
            at: Some(p.at),
            reason,
            name: what,
        });
    }
    out.rules.extend(compiled);
    Ok(file)
}

/// Every file of a dataset compiled as an evaluate compiles them: the
/// global file is read, not compiled (it has no rules of its own).
pub fn compile_rules<'a>(
    schema: &Schema,
    files: impl IntoIterator<Item = (&'a str, &'a str)> + Clone,
    others: Option<&[DatasetMapping]>,
) -> Result<CompiledRules, Uncompiled> {
    let globals = globals_of(files.clone())?;
    let mut out = CompiledRules::default();
    for (name, yaml) in files {
        if name != GLOBAL_FILE {
            compile_file(name, yaml, schema, globals.as_ref(), others, &mut out)?;
        }
    }
    if let Some(globals) = &globals {
        measures(globals, schema, others, &mut out)?;
    }
    Ok(out)
}

/// The global rules' measures (decision 0095), their references resolved
/// among `others` when given: one that does not compile refuses, as a
/// rule does.
fn measures(
    globals: &RulesFile,
    schema: &Schema,
    others: Option<&[DatasetMapping]>,
    out: &mut CompiledRules,
) -> Result<(), Uncompiled> {
    if globals.measures.is_none() {
        return Ok(());
    }
    if let Some(others) = others {
        references(globals, others, &mut out.tables, &mut out.referenced).map_err(|e| {
            let reason = match e {
                FactsError::Refused(class) => class,
                FactsError::Failed(_) => "internal",
            };
            Uncompiled::of(GLOBAL_FILE, reason)
        })?;
    }
    let (measures, problems) = compile_measures(globals, schema);
    if let Some(p) = problems.into_iter().next() {
        let (reason, what) = problem_reason(p.kind);
        return Err(Uncompiled {
            file: GLOBAL_FILE.to_owned(),
            rule: Some(p.rule),
            at: Some(p.at),
            reason,
            name: what,
        });
    }
    out.measures = measures;
    Ok(())
}

fn problem_reason(kind: ProblemKind) -> (&'static str, Option<String>) {
    match kind {
        ProblemKind::UnknownField(n) => ("unknown_field", Some(n)),
        ProblemKind::UnknownPopulation(n) => ("unknown_population", Some(n)),
        ProblemKind::UnknownList(n) => ("unknown_list", Some(n)),
        ProblemKind::UnknownTable(n) => ("unknown_table", Some(n)),
        ProblemKind::UnknownReference(n) => ("unknown_reference", Some(n)),
        ProblemKind::Missing(p) => ("missing_parameter", Some(p.to_owned())),
        ProblemKind::NotApplicable(p) => ("not_applicable", Some(p.to_owned())),
        // The value is the rule's, not shown: the parameter names it.
        ProblemKind::BadValue { parameter, .. } => ("bad_value", Some(parameter.to_owned())),
        ProblemKind::Expression(_) => ("expression_invalid", None),
        ProblemKind::NotSupported(what) => ("not_supported", Some(what.to_owned())),
        ProblemKind::MeasuredTwice(n) => ("measured_twice", Some(n)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quality_rules::check::FieldType;

    fn schema() -> Schema {
        let mut s = Schema::default();
        s.fields.insert("Kind".into(), FieldType::Text);
        s.fields.insert("Doc".into(), FieldType::Text);
        s
    }

    const GLOBALS: &str = r#"dataset: loans
lists:
  kinds: ["A", "B"]
named:
  digits:
    check: format
    pattern: '\d{5,12}'
    severity: major
    cause: capture
    alert: Digits only
"#;
    const KIND: &str = r#"dataset: loans
rules:
  - id: K-01
    field: Kind
    check: domain
    in: { list: kinds }
    severity: major
    cause: capture
    alert: Unknown kind
"#;
    const DOC: &str = r#"dataset: loans
rules:
  - id: D-01
    field: Doc
    extends: digits
"#;

    #[test]
    fn a_file_compiles_with_the_tables_global_rules() {
        let files = [
            (GLOBAL_FILE, GLOBALS),
            ("Kind.yaml", KIND),
            ("Doc.yaml", DOC),
        ];
        let out = compile_rules(&schema(), files, None).unwrap();
        let ids: Vec<_> = out.rules.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["K-01", "D-01"]);
    }

    #[test]
    fn without_them_it_names_the_file_rule_and_reason() {
        let files = [("Kind.yaml", KIND)];
        let e = compile_rules(&schema(), files, None).unwrap_err();
        assert_eq!(e.file, "Kind.yaml");
        assert_eq!(e.rule.as_deref(), Some("K-01"));
        assert_eq!(
            (e.reason, e.name.as_deref()),
            ("unknown_list", Some("kinds"))
        );
        assert!(e.describe().starts_with("Kind.yaml: K-01 (line"));
        let doc = compile_rules(&schema(), [("Doc.yaml", DOC)], None).unwrap_err();
        assert_eq!(doc.rule.as_deref(), Some("D-01"));
    }

    #[test]
    fn what_does_not_merge_refuses() {
        let twice = "dataset: loans\nlists:\n  kinds: [\"C\"]\n";
        let files = [(GLOBAL_FILE, GLOBALS), ("Other.yaml", twice)];
        let e = compile_rules(&schema(), files, None).unwrap_err();
        assert_eq!(
            (e.reason, e.name.as_deref()),
            ("declared_twice", Some("kinds"))
        );
        let unknown = DOC.replace("digits", "nope");
        let files = [(GLOBAL_FILE, GLOBALS), ("Doc.yaml", unknown.as_str())];
        let e = compile_rules(&schema(), files, None).unwrap_err();
        assert_eq!(e.reason, "unknown_named");
    }

    #[test]
    fn unreadable_global_rules_refuse() {
        let files = [(GLOBAL_FILE, "dataset: [")];
        let e = compile_rules(&schema(), files, None).unwrap_err();
        assert_eq!((e.file.as_str(), e.reason), (GLOBAL_FILE, "unreadable"));
    }
}
