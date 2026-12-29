//! A module's words in its permissions' texts (quality decision 0112,
//! ruling 7): a module declares words with their defaults in its
//! manifest's `permissions.labels` (`owner`: "owner" / "responsable") and
//! writes `{{owner}}`, or `{{Owner}}` for the capitalised word, in its
//! actions' and policies' descriptions; the module may later name the
//! installation's own words (`PUT /v1/labels`: "asesor"), which the core
//! keeps and puts in those texts wherever it shows them.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::module_menu::InLanguages;
use super::module_permissions::ModulePermissions;

/// The most words a module declares.
const MAX_WORDS: usize = 12;
/// The longest word's name (`owners`).
const MAX_NAME: usize = 20;
/// The longest word.
pub(super) const MAX_WORD: usize = 40;

/// Words by name, in each language the web speaks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleLabels {
    #[serde(default)]
    pub en: BTreeMap<String, String>,
    #[serde(default)]
    pub es: BTreeMap<String, String>,
}

impl ModuleLabels {
    fn of(&self, language: &str) -> &BTreeMap<String, String> {
        if language == "es" {
            &self.es
        } else {
            &self.en
        }
    }

    /// Whether every word is named as a word and reads as one.
    pub fn is_valid(&self) -> bool {
        [&self.en, &self.es].iter().all(|words| {
            words.len() <= MAX_WORDS && words.iter().all(|(n, w)| is_name(n) && is_word(w))
        })
    }

    /// Only the words `declared` names, the others dropped.
    pub fn within(mut self, declared: &ModuleLabels) -> Self {
        self.en.retain(|n, _| declared.en.contains_key(n));
        self.es.retain(|n, _| declared.es.contains_key(n));
        self
    }
}

/// A word's name: lower-case letters and `_`, starting with a letter.
fn is_name(name: &str) -> bool {
    (1..=MAX_NAME).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name.chars().all(|c| c.is_ascii_lowercase() || c == '_')
}

/// A word: printable, short, with nothing a page or a template would read
/// as markup.
pub(super) fn is_word(word: &str) -> bool {
    let w = word.trim();
    !w.is_empty()
        && w.chars().count() <= MAX_WORD
        && !w
            .chars()
            .any(|c| c.is_control() || matches!(c, '<' | '>' | '{' | '}' | '&' | '"' | '`'))
}

/// `text` with each `{{word}}` of `words` put in, `{{Word}}` capitalised;
/// an unknown placeholder is left as written.
pub(super) fn render(text: &str, words: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let name = &after[..end];
        match word_for(name, words) {
            Some(w) => out.push_str(&w),
            None => out.push_str(&rest[start..start + 4 + end]),
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

fn word_for(name: &str, words: &BTreeMap<String, String>) -> Option<String> {
    if let Some(w) = words.get(name) {
        return Some(w.trim().to_string());
    }
    let mut chars = name.chars();
    let first = chars.next()?;
    if !first.is_ascii_uppercase() {
        return None;
    }
    let lower: String = first.to_ascii_lowercase().to_string() + chars.as_str();
    let w = words.get(&lower)?.trim();
    let mut c = w.chars();
    let head = c.next()?;
    Some(head.to_uppercase().collect::<String>() + c.as_str())
}

/// The words in `language`: the installation's where it named one, the
/// module's defaults otherwise.
fn words(
    defaults: &ModuleLabels,
    installation: Option<&ModuleLabels>,
    language: &str,
) -> BTreeMap<String, String> {
    let mut out = defaults.of(language).clone();
    if let Some(own) = installation {
        for (n, w) in own.of(language) {
            if out.contains_key(n) {
                out.insert(n.clone(), w.clone());
            }
        }
    }
    out
}

fn render_both(
    text: &InLanguages,
    en: &BTreeMap<String, String>,
    es: &BTreeMap<String, String>,
) -> InLanguages {
    InLanguages {
        en: render(&text.en, en),
        es: render(&text.es, es),
    }
}

/// `permissions` with its descriptions in words: the installation's
/// (`installation`) over the module's defaults.
pub(super) fn rendered(
    mut permissions: ModulePermissions,
    installation: Option<&ModuleLabels>,
) -> ModulePermissions {
    let Some(defaults) = permissions.labels.clone() else {
        return permissions;
    };
    let en = words(&defaults, installation, "en");
    let es = words(&defaults, installation, "es");
    for a in &mut permissions.actions {
        a.description = render_both(&a.description, &en, &es);
    }
    for p in &mut permissions.policies {
        p.description = render_both(&p.description, &en, &es);
    }
    permissions
}

/// Why a module's words are refused.
#[derive(Debug, PartialEq, Eq)]
pub enum LabelsRefusal {
    /// The module declares no words (`permissions.labels`).
    NoWords,
    /// A word badly named or not a word.
    Invalid,
    /// The store did not answer.
    Unavailable(String),
}

impl super::UpdatesService {
    /// Keep `module`'s installation words (`PUT /v1/labels`): only those
    /// its manifest declares, each a word.
    pub async fn set_module_labels(
        &self,
        module: &str,
        labels: ModuleLabels,
    ) -> Result<(), LabelsRefusal> {
        let kept = (self.store.module_permissions().await).map_err(LabelsRefusal::Unavailable)?;
        let Some(declared) = kept.get(module).and_then(|p| p.labels.as_ref()) else {
            return Err(LabelsRefusal::NoWords);
        };
        if !labels.is_valid() {
            return Err(LabelsRefusal::Invalid);
        }
        let labels = labels.within(declared);
        (self.store.save_module_labels(module, &labels).await).map_err(LabelsRefusal::Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::module_permissions::{ModuleAction, ModulePolicy};

    fn words(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(n, w)| (n.to_string(), w.to_string()))
            .collect()
    }

    #[test]
    fn the_words_go_in_and_a_capital_asks_for_a_capital() {
        let w = words(&[("owner", "asesor"), ("owners", "asesores")]);
        assert_eq!(
            render("Ver a todos los {{owners}}", &w),
            "Ver a todos los asesores"
        );
        assert_eq!(render("{{Owner}}: su calidad", &w), "Asesor: su calidad");
        assert_eq!(render("{{group}} y {{x", &w), "{{group}} y {{x");
        assert_eq!(render("sin nada", &w), "sin nada");
    }

    #[test]
    fn the_installation_s_words_over_the_defaults_only_for_declared_words() {
        let defaults = ModuleLabels {
            en: words(&[("owner", "owner")]),
            es: words(&[("owner", "responsable")]),
        };
        let own = ModuleLabels {
            en: words(&[("owner", "advisor"), ("other", "x")]),
            es: BTreeMap::new(),
        };
        let p = ModulePermissions {
            actions: vec![ModuleAction {
                name: "quality:ViewOwnRecords".into(),
                description: InLanguages {
                    en: "As {{owner}}".into(),
                    es: "Como {{owner}}".into(),
                },
                resource: None,
                formerly: Vec::new(),
            }],
            policies: vec![ModulePolicy {
                name: "quality:Owner".into(),
                description: InLanguages {
                    en: "{{Owner}}".into(),
                    es: "{{Owner}}".into(),
                },
                actions: vec!["quality:ViewOwnRecords".into()],
                formerly: Vec::new(),
            }],
            labels: Some(defaults.clone()),
        };
        let r = rendered(p, Some(&own.clone().within(&defaults)));
        assert_eq!(r.actions[0].description.en, "As advisor");
        assert_eq!(r.actions[0].description.es, "Como responsable");
        assert_eq!(r.policies[0].description.en, "Advisor");
        assert_eq!(r.policies[0].description.es, "Responsable");
    }

    #[test]
    fn a_word_is_a_short_printable_text_and_a_name_a_lower_case_one() {
        assert!(ModuleLabels {
            en: words(&[("owner", "loan officer")]),
            es: words(&[("owner_group", "oficina")]),
        }
        .is_valid());
        for (n, w) in [
            ("Owner", "x"),
            ("owner", " "),
            ("owner", "<b>"),
            ("owner", "{{x}}"),
        ] {
            let bad = ModuleLabels {
                en: words(&[(n, w)]),
                es: BTreeMap::new(),
            };
            assert!(!bad.is_valid(), "{n} {w}");
        }
    }
}
