//! How a module's page follows the shell's theme and language inside its
//! frame (decision 0094, point 6): for each, the shell's values mapped to
//! the module's, the storage keys of this origin it writes, one same-origin
//! request under the module's route and whether the frame reloads.
//!
//! The block is checked here as the agent checks it; an invalid one is
//! dropped with a warning and the menu entry is kept.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};

use super::module_frame_bar::FrameBar;

/// The most storage keys one block may name.
const MAX_KEYS: usize = 4;
/// The longest storage key.
const MAX_KEY: usize = 64;
/// The longest template, mapped value, body field name or request path,
/// in characters.
const MAX_TEXT: usize = 200;
/// Storage keys the core owns: a module may read them, never declare them.
const CORE_KEYS: [&str; 2] = ["starlight-theme", "orq.lang"];
/// The shell's theme values and language values.
const THEMES: [&str; 2] = ["light", "dark"];
const LANGS: [&str; 2] = ["es", "en"];
/// The most transient query parameters.
const MAX_TRANSIENT: usize = 8;

/// How a module follows the shell's theme and language in its frame.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuFrame {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<Follow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<Follow>,
    /// Its own top bar, over which the shell puts its avatar (point 10;
    /// `None`: none declared, or an invalid one was dropped).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::module_frame_bar::lenient"
    )]
    pub bar: Option<FrameBar>,
    /// Query parameters of its pages the shell's address leaves out, and a
    /// frame opened from that address too (Grafana's `timezone`: a reload
    /// shows the platform's zone, not the one the page had).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transient: Vec<String>,
}

/// How a module follows one of the shell's settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Follow {
    /// The shell's value (`light`, `es`…) to the module's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<BTreeMap<String, String>>,
    /// localStorage keys of this origin and their templates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage: Option<BTreeMap<String, String>>,
    /// One same-origin call under the module's route.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<FrameRequest>,
    /// Whether the frame reloads after a change.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reload: bool,
}

/// A same-origin call: its method, its path relative to the module's route
/// and an optional flat JSON body of templates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameRequest {
    pub method: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<BTreeMap<String, String>>,
}

/// A frame block of any shape: one that does not parse is dropped with a
/// warning (the menu entry is kept), as an invalid one is.
pub(super) fn lenient<'de, D: Deserializer<'de>>(d: D) -> Result<Option<MenuFrame>, D::Error> {
    let raw = Option::<serde_json::Value>::deserialize(d)?;
    Ok(raw.and_then(|v| match serde_json::from_value(v) {
        Ok(frame) => Some(frame),
        Err(e) => {
            tracing::warn!("a module's menu frame does not parse, dropped: {e}");
            None
        }
    }))
}

/// Whether `frame` keeps within decision 0094's bounds, as the agent
/// checks them: a theme block takes `{theme}` only, a language block
/// `{lang}` only, transient parameters are up to 8 names. The bar is
/// checked on its own (`module_frame_bar`).
pub(super) fn is_valid(frame: &MenuFrame) -> bool {
    frame.transient.len() <= MAX_TRANSIENT
        && frame.transient.iter().all(|name| is_param(name))
        && frame
            .theme
            .as_ref()
            .is_none_or(|f| is_follow(f, "theme", &THEMES))
        && frame
            .lang
            .as_ref()
            .is_none_or(|f| is_follow(f, "lang", &LANGS))
}

fn is_follow(follow: &Follow, placeholder: &str, shell_values: &[&str]) -> bool {
    let values_ok = follow
        .values
        .iter()
        .flatten()
        .all(|(from, to)| shell_values.contains(&from.as_str()) && is_text(to));
    let storage = follow.storage.iter().flatten();
    let storage_ok = follow.storage.as_ref().is_none_or(|s| s.len() <= MAX_KEYS)
        && storage
            .clone()
            .all(|(key, template)| is_storage_key(key) && is_template(template, placeholder));
    let request_ok = follow.request.as_ref().is_none_or(|request| {
        matches!(request.method.as_str(), "GET" | "PUT" | "PATCH" | "POST")
            && is_request_path(&request.path, placeholder)
            && request
                .body
                .iter()
                .flatten()
                .all(|(key, template)| is_text(key) && is_template(template, placeholder))
    });
    values_ok && storage_ok && request_ok
}

/// `[A-Za-z0-9_.-]{1,64}`.
fn is_param(name: &str) -> bool {
    (1..=MAX_KEY).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// `[A-Za-z0-9_.:-]{1,64}`, none the core owns.
fn is_storage_key(key: &str) -> bool {
    (1..=MAX_KEY).contains(&key.len())
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-'))
        && !CORE_KEYS.contains(&key)
        && !key.starts_with("qd.")
}

/// A path relative to the module's route: no leading `/`, `//` or `..`
/// segment, and only `[A-Za-z0-9-._~/?=&+,{}]` (no scheme, `\`, `%`,
/// whitespace or fragment).
fn is_request_path(path: &str, placeholder: &str) -> bool {
    !path.is_empty()
        && is_template(path, placeholder)
        && !path.starts_with('/')
        && !path.contains("//")
        && path.split(['/', '?']).all(|s| s != "..")
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._~/?=&+,{}".contains(c))
}

/// 1 to [`MAX_TEXT`] characters, none a control one.
fn is_text(text: &str) -> bool {
    !text.is_empty() && text.chars().count() <= MAX_TEXT && !text.chars().any(char::is_control)
}

/// Up to [`MAX_TEXT`] characters, none a control one, with no brace but
/// those of `{<placeholder>}`.
fn is_template(template: &str, placeholder: &str) -> bool {
    template.chars().count() <= MAX_TEXT
        && !template.chars().any(char::is_control)
        && !template
            .replace(&format!("{{{placeholder}}}"), "")
            .contains(['{', '}'])
}

#[cfg(test)]
#[path = "module_frame_tests.rs"]
mod tests;
