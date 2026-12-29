//! A module's actions and managed policies, and the action its menu entry
//! requires, as the update agent tells them with the installed modules
//! (quality-sdk decision 0009). A module action acts on the installation as
//! a whole (resource `*`) or, declaring a `resource` kind, on resources of
//! that kind (`source/core`; decision 0107); each action and policy has the
//! module's name as its prefix (`bi-superset:Author`, `quality:ViewSources`).

use serde::{Deserialize, Serialize};

use super::module_menu::InLanguages;

/// The longest description taken.
const MAX_DESCRIPTION: usize = 200;
/// The longest name after the prefix (`Author`).
const MAX_VERB: usize = 64;
/// The most actions, and the most policies, a module may declare.
const MAX_ENTRIES: usize = 64;

/// What a module declares in its manifest's `permissions`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModulePermissions {
    #[serde(default)]
    pub actions: Vec<ModuleAction>,
    #[serde(default)]
    pub policies: Vec<ModulePolicy>,
    /// The words its descriptions name as `{{word}}`, with their defaults
    /// (quality decision 0112, ruling 7; `None`: none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<super::module_labels::ModuleLabels>,
}

/// One of a module's actions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleAction {
    pub name: String,
    pub description: InLanguages,
    /// The kind of resource it acts on (`source`): its resources are
    /// `<kind>/<name>`. None: the installation as a whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    /// The names it had before it was renamed: custom policies naming one
    /// are rewritten to this name ([`ModulePermissions::renames`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub formerly: Vec<String>,
}

/// One of a module's managed policies: it allows its actions on `*`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModulePolicy {
    pub name: String,
    pub description: InLanguages,
    pub actions: Vec<String>,
    /// The names it had before it was renamed: what was attached to one is
    /// attached to this policy ([`ModulePermissions::renames`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub formerly: Vec<String>,
}

/// A module's renamed actions and policies: `(earlier name, name now)`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Renames {
    pub actions: Vec<(String, String)>,
    pub policies: Vec<(String, String)>,
}

impl Renames {
    pub fn is_empty(&self) -> bool {
        self.actions.is_empty() && self.policies.is_empty()
    }
}

impl ModulePermissions {
    /// Its actions' and policies' earlier names, each with its name now.
    pub fn renames(&self) -> Renames {
        let pairs = |name: &str, before: &[String]| {
            before
                .iter()
                .map(|old| (old.clone(), name.to_string()))
                .collect::<Vec<_>>()
        };
        Renames {
            actions: (self.actions.iter())
                .flat_map(|a| pairs(&a.name, &a.formerly))
                .collect(),
            policies: (self.policies.iter())
                .flat_map(|p| pairs(&p.name, &p.formerly))
                .collect(),
        }
    }
}

/// Why a module's permissions or menu condition are refused (the
/// message's key and the name at fault).
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    /// An action or policy whose prefix is not the module's name, or a
    /// name not of the form `<prefix>:<Verb>`.
    ForeignName(String),
    /// An action of the core's catalog declared as the module's own.
    CoreAction(String),
    /// A name declared twice, or too many of them.
    Repeated(String),
    /// A description empty, too long or with control characters.
    BadDescription(String),
    /// Words badly named, too many or not words (`permissions.labels`).
    BadLabels,
    /// An action whose resource kind is not lower-case letters, digits
    /// and `-` (at most 32), starting with a letter.
    BadResourceKind(String),
    /// A policy or menu condition naming an action that is neither the
    /// core's nor the module's own.
    UnknownAction(String),
}

/// `<prefix>:<Verb>`: the parts, when `name` has that form.
pub(super) fn split(name: &str) -> Option<(&str, &str)> {
    let (prefix, verb) = name.split_once(':')?;
    let mut chars = verb.chars();
    let verb_ok = verb.len() <= MAX_VERB
        && chars.next().is_some_and(|c| c.is_ascii_uppercase())
        && chars.all(|c| c.is_ascii_alphanumeric());
    let prefix_ok = !prefix.is_empty()
        && prefix
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    (verb_ok && prefix_ok).then_some((prefix, verb))
}

/// Whether `action` is an action of the core's catalog or of `own`.
pub(super) fn is_known(action: &str, own: &ModulePermissions) -> bool {
    iam::catalog::action(action).is_some() || own.actions.iter().any(|a| a.name == action)
}

/// Check the permissions of the module `module` and the actions its menu
/// entry `requires` (any of them): each the core's, its own, or another
/// module's (an action no installed module declares hides the entry); none
/// at all is refused.
pub(super) fn check(
    module: &str,
    permissions: Option<&ModulePermissions>,
    requires: Option<&[String]>,
) -> Result<(), Refusal> {
    let empty = ModulePermissions::default();
    let own = permissions.unwrap_or(&empty);
    check_actions(module, own)?;
    check_policies(module, own)?;
    check_formerly(module, own)?;
    if own.labels.as_ref().is_some_and(|l| !l.is_valid()) {
        return Err(Refusal::BadLabels);
    }
    let Some(requires) = requires else {
        return Ok(());
    };
    if requires.is_empty() {
        return Err(Refusal::UnknownAction(String::new()));
    }
    for action in requires {
        let known = match split(action) {
            None => false,
            Some((prefix, _)) if prefix == module || prefix == CORE_PREFIX => is_known(action, own),
            Some(_) => true,
        };
        if !known {
            return Err(Refusal::UnknownAction(action.clone()));
        }
    }
    Ok(())
}

/// The prefix of the core's own actions.
const CORE_PREFIX: &str = "admin";

fn check_actions(module: &str, own: &ModulePermissions) -> Result<(), Refusal> {
    let mut seen = std::collections::BTreeSet::new();
    for a in &own.actions {
        own_name(module, &a.name)?;
        if iam::catalog::action(&a.name).is_some() {
            return Err(Refusal::CoreAction(a.name.clone()));
        }
        if !seen.insert(a.name.as_str()) || seen.len() > MAX_ENTRIES {
            return Err(Refusal::Repeated(a.name.clone()));
        }
        description(&a.name, &a.description)?;
        if a.resource.as_deref().is_some_and(|k| !resource_kind(k)) {
            return Err(Refusal::BadResourceKind(a.name.clone()));
        }
    }
    Ok(())
}

/// A resource kind: `source`, `dataset`, `pipeline`.
fn resource_kind(kind: &str) -> bool {
    kind.len() <= 32
        && kind.starts_with(|c: char| c.is_ascii_lowercase())
        && kind
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn check_policies(module: &str, own: &ModulePermissions) -> Result<(), Refusal> {
    let mut seen = std::collections::BTreeSet::new();
    for p in &own.policies {
        own_name(module, &p.name)?;
        if !seen.insert(p.name.as_str()) || seen.len() > MAX_ENTRIES {
            return Err(Refusal::Repeated(p.name.clone()));
        }
        description(&p.name, &p.description)?;
        if p.actions.is_empty() {
            return Err(Refusal::UnknownAction(p.name.clone()));
        }
        if let Some(a) = p.actions.iter().find(|a| !is_known(a, own)) {
            return Err(Refusal::UnknownAction(a.clone()));
        }
    }
    Ok(())
}

/// Each earlier name with the module's prefix, not of the core's catalog,
/// not a name declared now, given once across the actions (or policies).
fn check_formerly(module: &str, own: &ModulePermissions) -> Result<(), Refusal> {
    let renames = own.renames();
    let now_actions: std::collections::BTreeSet<&str> =
        own.actions.iter().map(|a| a.name.as_str()).collect();
    let now_policies: std::collections::BTreeSet<&str> =
        own.policies.iter().map(|p| p.name.as_str()).collect();
    for (pairs, now) in [
        (&renames.actions, &now_actions),
        (&renames.policies, &now_policies),
    ] {
        let mut seen = std::collections::BTreeSet::new();
        for (old, _) in pairs {
            own_name(module, old)?;
            if iam::catalog::action(old).is_some() {
                return Err(Refusal::CoreAction(old.clone()));
            }
            if now.contains(old.as_str()) || !seen.insert(old.as_str()) {
                return Err(Refusal::Repeated(old.clone()));
            }
        }
    }
    Ok(())
}

fn own_name(module: &str, name: &str) -> Result<(), Refusal> {
    match split(name) {
        Some((prefix, _)) if prefix == module => Ok(()),
        _ => Err(Refusal::ForeignName(name.to_string())),
    }
}

fn description(name: &str, d: &InLanguages) -> Result<(), Refusal> {
    let ok = [&d.en, &d.es].iter().all(|t| {
        let t = t.trim();
        !t.is_empty() && t.chars().count() <= MAX_DESCRIPTION && !t.chars().any(char::is_control)
    });
    if ok {
        Ok(())
    } else {
        Err(Refusal::BadDescription(name.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &str) -> InLanguages {
        InLanguages {
            en: t.into(),
            es: t.into(),
        }
    }

    fn action(name: &str) -> ModuleAction {
        ModuleAction {
            name: name.into(),
            description: text("Create charts"),
            resource: None,
            formerly: Vec::new(),
        }
    }

    fn policy(name: &str, actions: &[&str]) -> ModulePolicy {
        ModulePolicy {
            name: name.into(),
            description: text("BI authors"),
            actions: actions.iter().map(|a| a.to_string()).collect(),
            formerly: Vec::new(),
        }
    }

    fn superset() -> ModulePermissions {
        ModulePermissions {
            actions: vec![
                action("bi-superset:Author"),
                action("bi-superset:Administer"),
            ],
            policies: vec![
                policy("bi-superset:Authors", &["bi-superset:Author"]),
                policy(
                    "bi-superset:Administrators",
                    &["bi-superset:Author", "bi-superset:Administer"],
                ),
            ],
            labels: None,
        }
    }

    #[test]
    fn an_action_may_act_on_resources_of_a_kind() {
        let mut p = superset();
        p.actions[0].resource = Some("dashboard".into());
        assert_eq!(check("bi-superset", Some(&p), None), Ok(()));
        for bad in ["", "Dashboard", "dash/board", "9lives", &"x".repeat(33)] {
            p.actions[0].resource = Some(bad.to_string());
            assert_eq!(
                check("bi-superset", Some(&p), None),
                Err(Refusal::BadResourceKind("bi-superset:Author".into())),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn a_modules_own_actions_and_policies_are_taken() {
        let p = superset();
        assert_eq!(check("bi-superset", Some(&p), None), Ok(()));
        assert_eq!(
            check(
                "bi-superset",
                Some(&p),
                Some(&["bi-superset:Author".into()])
            ),
            Ok(())
        );
        assert_eq!(
            check("bi-superset", Some(&p), Some(&["admin:ViewAudit".into()])),
            Ok(())
        );
        assert_eq!(check("docs", None, None), Ok(()));
        let mut with_core = superset();
        with_core.policies[0].actions.push("admin:ViewAudit".into());
        assert_eq!(check("bi-superset", Some(&with_core), None), Ok(()));
    }

    #[test]
    fn a_menu_may_require_any_of_several_actions_another_modules_too() {
        let any: Vec<String> = [
            "quality:ViewResults",
            "bi-superset:Author",
            "admin:ViewAudit",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(check("bi-superset", Some(&superset()), Some(&any)), Ok(()));
        let mut bad = any.clone();
        bad.push("bi-superset:Fly".into());
        assert_eq!(
            check("bi-superset", Some(&superset()), Some(&bad)),
            Err(Refusal::UnknownAction("bi-superset:Fly".into()))
        );
    }

    #[test]
    fn a_foreign_prefix_or_a_core_action_is_refused() {
        let mut foreign = superset();
        foreign.actions.push(action("lake-rustfs:Author"));
        assert_eq!(
            check("bi-superset", Some(&foreign), None),
            Err(Refusal::ForeignName("lake-rustfs:Author".into()))
        );
        let mut foreign_policy = superset();
        foreign_policy.policies.push(policy("other:Authors", &[]));
        assert!(matches!(
            check("bi-superset", Some(&foreign_policy), None),
            Err(Refusal::ForeignName(_))
        ));
        let core = ModulePermissions {
            actions: vec![action("admin:Configure")],
            policies: vec![],
            labels: None,
        };
        assert_eq!(
            check("admin", Some(&core), None),
            Err(Refusal::CoreAction("admin:Configure".into()))
        );
        for bad in [
            "bi-superset:author",
            "bi-superset:",
            "bi-superset",
            ":Author",
        ] {
            let p = ModulePermissions {
                actions: vec![action(bad)],
                policies: vec![],
                labels: None,
            };
            assert!(
                matches!(
                    check("bi-superset", Some(&p), None),
                    Err(Refusal::ForeignName(_))
                ),
                "{bad}"
            );
        }
    }

    #[test]
    fn unknown_actions_repeats_and_bad_descriptions_are_refused() {
        let mut unknown = superset();
        unknown.policies[0].actions.push("other:Author".into());
        assert_eq!(
            check("bi-superset", Some(&unknown), None),
            Err(Refusal::UnknownAction("other:Author".into()))
        );
        let req = |actions: &[&str]| actions.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        assert_eq!(
            check(
                "bi-superset",
                Some(&superset()),
                Some(&req(&["bi-superset:Fly"]))
            ),
            Err(Refusal::UnknownAction("bi-superset:Fly".into()))
        );
        assert!(check("docs", None, Some(&req(&["not an action"]))).is_err());
        assert_eq!(
            check("docs", None, Some(&req(&["admin:Fly"]))),
            Err(Refusal::UnknownAction("admin:Fly".into()))
        );
        assert!(check("docs", None, Some(&[])).is_err(), "requires nothing");
        let mut twice = superset();
        twice.actions.push(action("bi-superset:Author"));
        assert!(matches!(
            check("bi-superset", Some(&twice), None),
            Err(Refusal::Repeated(_))
        ));
        let mut blank = superset();
        blank.actions[0].description.es = " ".into();
        assert!(matches!(
            check("bi-superset", Some(&blank), None),
            Err(Refusal::BadDescription(_))
        ));
        let mut empty = superset();
        empty.policies[0].actions.clear();
        assert!(check("bi-superset", Some(&empty), None).is_err());
    }

    #[test]
    fn a_renamed_action_or_policy_names_what_it_was() {
        let mut p = superset();
        p.actions[0].formerly = vec!["bi-superset:Write".into()];
        p.policies[0].formerly = vec!["bi-superset:Writers".into()];
        assert_eq!(check("bi-superset", Some(&p), None), Ok(()));
        assert_eq!(
            p.renames(),
            Renames {
                actions: vec![("bi-superset:Write".into(), "bi-superset:Author".into())],
                policies: vec![("bi-superset:Writers".into(), "bi-superset:Authors".into())],
            }
        );
        for (bad, why) in [
            (
                "quality:Write",
                Refusal::ForeignName("quality:Write".into()),
            ),
            (
                "bi-superset:Administer",
                Refusal::Repeated("bi-superset:Administer".into()),
            ),
            (
                "admin:ViewAudit",
                Refusal::ForeignName("admin:ViewAudit".into()),
            ),
        ] {
            let mut p = superset();
            p.actions[0].formerly = vec![bad.into()];
            assert_eq!(check("bi-superset", Some(&p), None), Err(why), "{bad}");
        }
        let mut p = superset();
        p.actions[0].formerly = vec!["bi-superset:Write".into()];
        p.actions[1].formerly = vec!["bi-superset:Write".into()];
        assert_eq!(
            check("bi-superset", Some(&p), None),
            Err(Refusal::Repeated("bi-superset:Write".into()))
        );
    }
}
