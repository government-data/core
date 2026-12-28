//! A module's route and menu entry, as the update agent tells them with the
//! installed modules (quality-sdk decision 0002, the amendment to steps 3,
//! 7 and 9): the path its route serves on the web entry point, and the
//! entry the apps menu shows, in English and Spanish.

use serde::{Deserialize, Serialize};

use super::module_frame::{is_valid, MenuFrame};

/// The longest label taken.
const MAX_LABEL: usize = 80;
/// The longest path taken.
const MAX_PATH: usize = 200;
/// The largest icon taken (quality-sdk decision 0022).
const MAX_ICON_BYTES: usize = 16 * 1024;

/// One text in each language the web speaks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InLanguages {
    pub en: String,
    pub es: String,
}

impl InLanguages {
    /// The text in `language` (`es`, else English).
    pub fn get(&self, language: &str) -> &str {
        if language == "es" {
            &self.es
        } else {
            &self.en
        }
    }
}

/// What a person must hold on some resource to see a menu entry
/// (quality-sdk decision 0009): one action, or any of several (BI's: whoever
/// may see results, author or administer it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MenuRequires {
    One(String),
    AnyOf(Vec<String>),
}

impl MenuRequires {
    /// Its actions; holding one is enough.
    pub fn actions(&self) -> &[String] {
        match self {
            Self::One(action) => std::slice::from_ref(action),
            Self::AnyOf(actions) => actions,
        }
    }
}

/// The entry of a module in the apps menu: its name, the page it opens and
/// what a person must hold on some resource to see it (quality-sdk
/// decision 0009; `None`: everyone sees it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleMenu {
    pub label: InLanguages,
    pub path: InLanguages,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires: Option<MenuRequires>,
    /// Its icon, an SVG's text the agent checked (quality-sdk decision
    /// 0022; `None`: no icon). Served on this site by the account's apps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// How its page follows the shell's theme and language in its frame
    /// (decision 0094, point 6; `None`: it declares none, or an invalid
    /// block was dropped).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::module_frame::lenient"
    )]
    pub frame: Option<MenuFrame>,
    /// The page a person lands on when every action they hold is one of
    /// its actions (quality decision 0112: an owner of records lands on the
    /// owners' dashboard, not the platform's home; `None`: no landing).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landing: Option<MenuLanding>,
}

/// A menu entry's landing page: who lands there (a person not an
/// administrator, holding at least one action and none but these) and the
/// page, under the module's route, in each language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuLanding {
    pub actions: Vec<String>,
    pub path: InLanguages,
}

/// The most actions a landing names.
const MAX_LANDING_ACTIONS: usize = 32;

impl MenuLanding {
    /// Whether a person who is not an administrator and holds `held` lands
    /// here: they hold one action at least, each of them the landing's.
    pub fn takes(&self, held: &[String]) -> bool {
        !held.is_empty() && held.iter().all(|a| self.actions.contains(a))
    }

    fn is_valid(&self, route: &str) -> bool {
        (1..=MAX_LANDING_ACTIONS).contains(&self.actions.len())
            && self.actions.iter().all(|a| {
                a.len() <= MAX_LABEL
                    && a.split_once(':')
                        .is_some_and(|(m, n)| !m.is_empty() && !n.is_empty())
                    && a.chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_'))
            })
            && [&self.path.en, &self.path.es]
                .iter()
                .all(|p| is_under(p, route))
    }
}

impl ModuleMenu {
    /// Drop an invalid frame block, with a warning naming `module`: the
    /// entry itself is kept (decision 0094); an invalid bar alone drops the
    /// bar and keeps the rest of the frame.
    pub(super) fn drop_invalid_frame(&mut self, module: &str) {
        if let Some(frame) = &mut self.frame {
            if frame
                .bar
                .as_ref()
                .is_some_and(|b| !super::module_frame_bar::is_valid(b))
            {
                tracing::warn!("module {module}: its menu frame's bar is out of bounds, dropped");
                frame.bar = None;
            }
        }
        if self.frame.as_ref().is_some_and(|f| !is_valid(f)) {
            tracing::warn!("module {module}: its menu frame is out of bounds, dropped");
            self.frame = None;
        }
    }
}

/// Why a module's route or menu is refused (the message's key).
pub(super) enum Refusal {
    BadRoutePath,
    MenuWithoutRoute,
    BadMenu,
}

/// Check a module's `route_path` and `menu`: the route is one segment
/// (`/docs`), the menu needs the route, its labels are printable and its
/// paths stay under the route.
pub(super) fn check(route_path: Option<&str>, menu: Option<&ModuleMenu>) -> Result<(), Refusal> {
    if let Some(route) = route_path {
        if !is_route_path(route) {
            return Err(Refusal::BadRoutePath);
        }
    }
    let Some(menu) = menu else {
        return Ok(());
    };
    let Some(route) = route_path else {
        return Err(Refusal::MenuWithoutRoute);
    };
    let labels_ok = [&menu.label.en, &menu.label.es].iter().all(|l| {
        let l = l.trim();
        !l.is_empty() && l.chars().count() <= MAX_LABEL && !l.chars().any(char::is_control)
    });
    let paths_ok = [&menu.path.en, &menu.path.es]
        .iter()
        .all(|p| is_under(p, route));
    let icon_ok = menu.icon.as_deref().is_none_or(is_icon);
    let landing_ok = menu.landing.as_ref().is_none_or(|l| l.is_valid(route));
    if labels_ok && paths_ok && icon_ok && landing_ok {
        Ok(())
    } else {
        Err(Refusal::BadMenu)
    }
}

/// An SVG of at most [`MAX_ICON_BYTES`] with no script: the agent checks
/// it fully; this keeps what is served to people within the same bounds.
fn is_icon(svg: &str) -> bool {
    let lower = svg.to_ascii_lowercase();
    svg.len() <= MAX_ICON_BYTES
        && lower.contains("<svg")
        && !lower.contains("<script")
        && !lower.contains("<foreignobject")
}

/// `/` and one segment of lower-case letters, digits and `-`.
fn is_route_path(path: &str) -> bool {
    path.strip_prefix('/').is_some_and(|seg| {
        !seg.is_empty()
            && path.len() <= MAX_PATH
            && seg
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    })
}

/// The route itself or a path under it, with no query, fragment, `..` or
/// empty segment.
fn is_under(path: &str, route: &str) -> bool {
    let rest = match path.strip_prefix(route) {
        Some("") => return true,
        Some(rest) => rest,
        None => return false,
    };
    let Some(rest) = rest.strip_prefix('/') else {
        return false;
    };
    // Only the last segment may be empty (a trailing `/`).
    let segments: Vec<&str> = rest.split('/').collect();
    let last = segments.len() - 1;
    path.len() <= MAX_PATH
        && segments
            .iter()
            .enumerate()
            .all(|(i, s)| (i == last || !s.is_empty()) && *s != "." && *s != "..")
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu(en: &str, es: &str) -> ModuleMenu {
        ModuleMenu {
            label: InLanguages {
                en: "User guide".into(),
                es: "Guía de usuario".into(),
            },
            path: InLanguages {
                en: en.into(),
                es: es.into(),
            },
            requires: None,
            icon: None,
            frame: None,
            landing: None,
        }
    }

    #[test]
    fn a_route_and_its_menu_are_taken() {
        assert!(check(Some("/docs"), Some(&menu("/docs/", "/docs/es/"))).is_ok());
        assert!(check(Some("/docs"), Some(&menu("/docs", "/docs/es/inicio"))).is_ok());
        assert!(check(Some("/docs"), None).is_ok());
        assert!(check(None, None).is_ok());
    }

    #[test]
    fn a_bad_route_is_refused() {
        for bad in ["docs", "/", "/Docs", "/docs/", "/a/b", "/docs?x", "/do cs"] {
            assert!(
                matches!(check(Some(bad), None), Err(Refusal::BadRoutePath)),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_menu_needs_the_route_and_stays_under_it() {
        assert!(matches!(
            check(None, Some(&menu("/docs/", "/docs/es/"))),
            Err(Refusal::MenuWithoutRoute)
        ));
        for (en, es) in [
            ("/docsx/", "/docs/"),
            ("/other/", "/docs/"),
            ("/docs/../api/", "/docs/"),
            ("/docs//x", "/docs/"),
            ("/docs/?q=1", "/docs/"),
            ("https://evil.test/docs/", "/docs/"),
        ] {
            assert!(
                matches!(
                    check(Some("/docs"), Some(&menu(en, es))),
                    Err(Refusal::BadMenu)
                ),
                "{en}"
            );
        }
        let mut no_label = menu("/docs/", "/docs/");
        no_label.label.es = " ".into();
        assert!(matches!(
            check(Some("/docs"), Some(&no_label)),
            Err(Refusal::BadMenu)
        ));
    }

    #[test]
    fn an_icon_is_an_svg_without_script_within_its_size() {
        let with = |icon: String| {
            let mut m = menu("/docs/", "/docs/");
            m.icon = Some(icon);
            check(Some("/docs"), Some(&m))
        };
        let svg = |inside: &str| format!(r#"<svg viewBox="0 0 24 24">{inside}</svg>"#);
        assert!(with(svg(r#"<path d="M1 1"/>"#)).is_ok());
        for bad in [
            svg("<SCRIPT>x</SCRIPT>"),
            svg("<foreignObject/>"),
            "<html/>".into(),
            svg(&"<path/>".repeat(MAX_ICON_BYTES / 7)),
        ] {
            assert!(matches!(with(bad), Err(Refusal::BadMenu)));
        }
    }

    #[test]
    fn the_text_in_the_language_asked() {
        let m = menu("/docs/", "/docs/es/");
        assert_eq!(m.path.get("es"), "/docs/es/");
        assert_eq!(m.path.get("en"), "/docs/");
        assert_eq!(m.path.get("fr"), "/docs/");
    }

    #[test]
    fn a_landing_stays_under_the_route_and_takes_who_holds_only_its_actions() {
        let mut m = menu("/bi/", "/bi/");
        let landing = |actions: &[&str], path: &str| MenuLanding {
            actions: actions.iter().map(|a| a.to_string()).collect(),
            path: InLanguages {
                en: path.into(),
                es: path.into(),
            },
        };
        m.landing = Some(landing(
            &["quality:ViewOwnRecords"],
            "/bi/superset/dashboard/x/",
        ));
        assert!(check(Some("/bi"), Some(&m)).is_ok());
        for bad in [
            landing(&[], "/bi/x/"),
            landing(&["ViewOwnRecords"], "/bi/x/"),
            landing(&["quality:View Own"], "/bi/x/"),
            landing(&["quality:ViewOwnRecords"], "/docs/"),
        ] {
            m.landing = Some(bad);
            assert!(matches!(
                check(Some("/bi"), Some(&m)),
                Err(Refusal::BadMenu)
            ));
        }
        let l = landing(
            &["quality:ViewOwnRecords", "quality:ViewAllOwners"],
            "/bi/x/",
        );
        let held = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(l.takes(&held(&["quality:ViewOwnRecords"])));
        assert!(!l.takes(&held(&["quality:ViewOwnRecords", "quality:ViewRules"])));
        assert!(!l.takes(&held(&[])));
    }
}
