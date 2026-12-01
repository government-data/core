//! A module's own top bar, over which the shell puts its avatar (decision
//! 0094, point 10): one CSS selector for the bar, up to eight selectors of
//! the module's controls to hide and the room, in rem, kept free at the
//! bar's right end.
//!
//! The shell builds CSS from these parts alone, so each selector is checked
//! to a narrow grammar here, as the agent checks it; an invalid `bar` is
//! dropped with a warning and the rest of the frame is kept.

use serde::{Deserialize, Deserializer, Serialize};

/// The most selectors `hide` may name.
const MAX_HIDE: usize = 8;
/// The longest selector, in characters.
const MAX_SELECTOR: usize = 200;
/// The room kept free at the bar's right end, in rem.
const ROOM: std::ops::RangeInclusive<u8> = 1..=16;
/// The pseudo-classes a selector may use (the functional ones with their
/// opening parenthesis).
const PSEUDOS: [&str; 10] = [
    ":not(",
    ":has(",
    ":is(",
    ":where(",
    ":first-child",
    ":last-child",
    ":nth-child(",
    ":nth-of-type(",
    ":first-of-type",
    ":last-of-type",
];

/// The module's own top bar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameBar {
    /// The bar: one CSS selector.
    pub selector: String,
    /// The module's controls the shell hides (its own account menu…).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hide: Vec<String>,
    /// The room kept free at the bar's right end for the avatar, in rem.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<u8>,
}

/// A bar of any shape: one that does not parse is dropped with a warning,
/// the rest of the frame kept.
pub(super) fn lenient<'de, D: Deserializer<'de>>(d: D) -> Result<Option<FrameBar>, D::Error> {
    let raw = Option::<serde_json::Value>::deserialize(d)?;
    Ok(raw.and_then(|v| match serde_json::from_value(v) {
        Ok(bar) => Some(bar),
        Err(e) => {
            tracing::warn!("a module's frame bar does not parse, dropped: {e}");
            None
        }
    }))
}

/// Whether `bar` keeps within point 10's bounds.
pub(super) fn is_valid(bar: &FrameBar) -> bool {
    is_selector(&bar.selector)
        && bar.hide.len() <= MAX_HIDE
        && bar.hide.iter().all(|s| is_selector(s))
        && bar.room.is_none_or(|r| ROOM.contains(&r))
}

/// One CSS selector of the subset the shell accepts, as the agent checks
/// it: 1 to [`MAX_SELECTOR`] characters of `[A-Za-z0-9 _#.>+~*()[]="^$|-]`
/// and `:`, not blank, no `url(` in any case; `[]` and `()` nest correctly
/// and `"` is paired, a quoted value only inside `[...]` (brackets and
/// parentheses in it are literal); every `:` starts one of [`PSEUDOS`] (so
/// no `::`). Nothing else: no comma, `{ } ; @ \ / < ! ' %` or control
/// character.
pub(super) fn is_selector(selector: &str) -> bool {
    let len = selector.chars().count();
    (1..=MAX_SELECTOR).contains(&len)
        && !selector.trim().is_empty()
        && selector.chars().all(is_selector_char)
        && !selector.to_ascii_lowercase().contains("url(")
        && !selector.contains("::")
        && selector
            .match_indices(':')
            .all(|(i, _)| PSEUDOS.iter().any(|p| starts_pseudo(&selector[i..], p)))
        && is_nested(selector)
}

fn is_selector_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || " _#.>+~*()[]=\"^$|-:".contains(c)
}

/// `rest` starts with `pseudo`, and a name without `(` ends there
/// (`:first-child`, not `:first-childish`).
fn starts_pseudo(rest: &str, pseudo: &str) -> bool {
    rest.strip_prefix(pseudo).is_some_and(|after| {
        pseudo.ends_with('(')
            || !after.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    })
}

/// `[]` and `()` nest correctly, `"` is paired and opens only right inside
/// `[...]`; inside a quoted value brackets are literal.
fn is_nested(selector: &str) -> bool {
    let mut open = Vec::new();
    let mut quoted = false;
    for c in selector.chars() {
        match (quoted, c) {
            (true, '"') => quoted = false,
            (true, _) => {}
            (false, '"') if open.last() == Some(&'[') => quoted = true,
            (false, '"') => return false,
            (false, '[' | '(') => open.push(c),
            (false, ']') if open.pop() != Some('[') => return false,
            (false, ')') if open.pop() != Some('(') => return false,
            _ => {}
        }
    }
    !quoted && open.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_selectors_the_modules_declare_are_taken() {
        for good in [
            "header",
            r#"header button:has(img[alt="User avatar"])"#,
            "#main-menu",
            r#"#main-menu li:has([data-test="format-painter"])"#,
            "#main-menu li:has(.f16)",
            "header:not(.page-header)",
            "header:not(.page-header) > :last-child",
            "header.header",
            "header.topbar",
            "ul > li:nth-child(2n+1) ~ li:first-of-type",
            r#"a[href^="x"][class*="y"][lang|="es"][id$="z"]"#,
            "div:is(.a):where(.b) + *:last-of-type:first-child:nth-of-type(1)",
            r#"#main-menu li:has([data-menu-id$="theme-sub-menu"])"#,
            r#"[title="a ] ( b"]"#,
            r#"a:not([b="c"])"#,
        ] {
            assert!(is_selector(good), "{good}");
        }
    }

    #[test]
    fn anything_else_is_refused() {
        for bad in [
            "",
            "a, b",
            "a { color: red }",
            "a;b",
            "@import x",
            r"a\62",
            "a/b",
            "a < b",
            "a!important",
            "a[title='x']",
            "a%",
            "a::before",
            "a:hover",
            "a:first-childish",
            "a:nth-last-child(1)",
            "a:not(.b",
            "a.b)",
            "a[b",
            "a]b[",
            "a:not([b)]",
            "a:not(b))",
            "   ",
            "a:NOT(b)",
            "a:not",
            "a:",
            r#"a:not("b")"#,
            r#"[x="URL(y)"]"#,
            "a\u{7f}",
            "a&b",
            r#"a"b""#,
            r#"a[b="c]"#,
            r#"a[b="c:d"]"#,
            "a:has(url(x))",
            "a:is(URL(x))",
            "a\tb",
            "a\nb",
            "café",
        ] {
            assert!(!is_selector(bad), "{bad:?}");
        }
        assert!(is_selector(&"a".repeat(MAX_SELECTOR)));
        assert!(!is_selector(&"a".repeat(MAX_SELECTOR + 1)));
    }

    fn bar(hide: usize, room: Option<u8>) -> FrameBar {
        FrameBar {
            selector: "header".into(),
            hide: vec![".x".into(); hide],
            room,
        }
    }

    #[test]
    fn hide_and_room_stay_within_their_bounds() {
        assert!(is_valid(&bar(0, None)));
        assert!(is_valid(&bar(MAX_HIDE, Some(1))));
        assert!(is_valid(&bar(1, Some(16))));
        assert!(!is_valid(&bar(MAX_HIDE + 1, None)));
        assert!(!is_valid(&bar(0, Some(0))));
        assert!(!is_valid(&bar(0, Some(17))));
        let mut bad_hide = bar(1, None);
        bad_hide.hide.push("a, b".into());
        assert!(!is_valid(&bad_hide));
        let mut bad_selector = bar(0, None);
        bad_selector.selector = "a::after".into();
        assert!(!is_valid(&bad_selector));
    }
}
