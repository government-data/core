//! The platform's notifications (decision 0113): what a person sees in the
//! shell's bell. A notification is a **keyed operation**: its producer (the
//! core or a module) always writes to the same stable key
//! (`core:update:1.4.2`, `quality:cut:<id>`), so an operation in progress is
//! one row that advances (`running` with its stage), then ends (`done`,
//! `failed`) or is a one-off `notice`.
//!
//! Who sees one is a **permission**, not a list of people
//! ([`Audience`]): it is evaluated when it is delivered, so whoever loses the
//! permission stops seeing it. Texts come in both of the platform's
//! languages ([`Texts`]); the browser shows the person's.
//!
//! Finished notifications go [`RETENTION`] after their last change; a
//! `running` one never expires by age (the shell says "no news" once it was
//! not touched for [`STALE_AFTER`]).

use std::time::Duration;

mod kept;

pub use kept::{stale, Notification, NotificationStore, PersonalState, Written};

/// How long a finished (`done`, `failed`, `notice`) or removed notification
/// is kept after its last change (the user's ruling of 2026-12-24).
pub const RETENTION: Duration = Duration::from_secs(3 * 24 * 3600);

/// A `running` notification not touched for this long is shown as "no news
/// since …" (it is not removed).
pub const STALE_AFTER: Duration = Duration::from_secs(24 * 3600);

/// The longest key, its producer's name included.
pub const KEY_MAX: usize = 200;
/// The longest title, per language (characters).
pub const TITLE_MAX: usize = 200;
/// The longest detail, per language (characters).
pub const DETAIL_MAX: usize = 2000;
/// The longest stage name, per language (characters).
pub const STAGE_MAX: usize = 100;
/// The most steps an operation may count.
pub const STEPS_MAX: u32 = 1000;
/// The longest link (a path of the shell).
pub const LINK_MAX: usize = 500;
/// The longest resource of an audience.
pub const RESOURCE_MAX: usize = 300;
/// The most facts a notification lists.
pub const FACTS_MAX: usize = 12;
/// The longest fact label, per language (characters).
pub const FACT_LABEL_MAX: usize = 60;
/// The longest fact value (characters).
pub const FACT_VALUE_MAX: usize = 300;
/// The most permissions an "all of" audience names ([`Audience::AllOf`]).
pub const ALL_OF_MAX: usize = 8;

/// The audience meaning "the installation's administrators" (the `admin`
/// role).
pub const ADMIN_AUDIENCE: &str = "admin";

/// A notification's key: `<producer>:<rest>`. The producer is a module's
/// name (lower case letters, digits and `-`); the rest letters, digits and
/// `. _ - : ~`, at most [`KEY_MAX`] in all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationKey(String);

/// Why something a producer wrote was refused: the field and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid {
    pub field: &'static str,
    pub why: &'static str,
}

fn invalid(field: &'static str, why: &'static str) -> Invalid {
    Invalid { field, why }
}

fn producer_char(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'
}

fn rest_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':' | b'~')
}

impl NotificationKey {
    /// Check `raw` as a key written by `producer`: it must start with
    /// `<producer>:` (a module writes under its own name only).
    pub fn parse(producer: &str, raw: &str) -> Result<Self, Invalid> {
        if raw.is_empty() || raw.len() > KEY_MAX {
            return Err(invalid("key", "length"));
        }
        let Some((owner, rest)) = raw.split_once(':') else {
            return Err(invalid("key", "producer"));
        };
        if owner.is_empty() || !owner.bytes().all(producer_char) || owner != producer {
            return Err(invalid("key", "producer"));
        }
        if rest.is_empty() || !rest.bytes().all(rest_char) {
            return Err(invalid("key", "character"));
        }
        Ok(Self(raw.to_string()))
    }

    /// The key as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Who wrote it (the part before the first `:`).
    #[must_use]
    pub fn producer(&self) -> &str {
        self.0.split_once(':').map_or("", |(p, _)| p)
    }
}

/// Where an operation stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationState {
    /// Under way: it advances (its stage, `n of m`).
    Running,
    /// Ended well.
    Done,
    /// Ended badly.
    Failed,
    /// Something to know, no operation behind it.
    Notice,
}

impl NotificationState {
    /// `running`, `done`, `failed` or `notice`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Notice => "notice",
        }
    }

    /// The state named `raw`.
    pub fn parse(raw: &str) -> Result<Self, Invalid> {
        match raw {
            "running" => Ok(Self::Running),
            "done" => Ok(Self::Done),
            "failed" => Ok(Self::Failed),
            "notice" => Ok(Self::Notice),
            _ => Err(invalid("state", "unknown")),
        }
    }

    /// Whether it is over (it expires by age).
    #[must_use]
    pub fn finished(self) -> bool {
        self != Self::Running
    }
}

/// A text in both of the platform's languages.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Texts {
    pub es: String,
    pub en: String,
}

impl Texts {
    /// Both languages, trimmed: each 1 to `max` characters, no control
    /// characters but new lines (`multiline`).
    pub fn checked(
        es: &str,
        en: &str,
        field: &'static str,
        max: usize,
        multiline: bool,
    ) -> Result<Self, Invalid> {
        let one = |s: &str| -> Result<String, Invalid> {
            let s = s.trim();
            if s.is_empty() {
                return Err(invalid(field, "empty"));
            }
            if s.chars().count() > max {
                return Err(invalid(field, "length"));
            }
            if s.chars()
                .any(|c| c.is_control() && !(multiline && c == '\n'))
            {
                return Err(invalid(field, "character"));
            }
            Ok(s.to_string())
        };
        Ok(Self {
            es: one(es)?,
            en: one(en)?,
        })
    }
}

/// How far an operation is: the stage it is in and, when it counts them,
/// `step` of `steps`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Progress {
    pub stage: Option<Texts>,
    pub step: Option<u32>,
    pub steps: Option<u32>,
}

impl Progress {
    /// `step` and `steps` go together, `1 <= step <= steps <= STEPS_MAX`.
    pub fn checked(
        stage: Option<Texts>,
        step: Option<u32>,
        steps: Option<u32>,
    ) -> Result<Self, Invalid> {
        match (step, steps) {
            (None, None) => {}
            (Some(n), Some(m)) if n >= 1 && n <= m && m <= STEPS_MAX => {}
            _ => return Err(invalid("progress", "steps")),
        }
        Ok(Self { stage, step, steps })
    }
}

/// Who sees a notification, evaluated at delivery with the platform's IAM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Audience {
    /// The `admin` role.
    Admin,
    /// Whoever may do `action` on `resource` (`*` for an action on the
    /// installation as a whole), as a request would be judged.
    Permission { action: String, resource: String },
    /// Whoever may do every `(action, resource)` named, each judged as a
    /// request would be: a notification that names two subjects (two
    /// sources on one engine) is for whoever may see both, and no one
    /// who may see only one. At least two, at most [`ALL_OF_MAX`], no two
    /// alike.
    AllOf(Vec<(String, String)>),
}

impl Audience {
    /// An audience a producer may name: `admin`, or one of its own actions
    /// (`<producer>:Name`) on a resource. The core may name any action.
    pub fn checked(producer: &str, action: &str, resource: &str) -> Result<Self, Invalid> {
        Self::checked_also(producer, action, resource, &[])
    }

    /// As [`Self::checked`], and also one of `also`: actions of other
    /// modules the producer may name (those of a module that relies on a
    /// capability it provides: the orchestrator shows quality's process of
    /// a source only to whoever holds `quality:ViewSources` on it, quality
    /// decision 0118).
    pub fn checked_also(
        producer: &str,
        action: &str,
        resource: &str,
        also: &[String],
    ) -> Result<Self, Invalid> {
        let resource = resource.trim();
        if resource.is_empty()
            || resource.len() > RESOURCE_MAX
            || resource.chars().any(char::is_control)
        {
            return Err(invalid("audience.resource", "invalid"));
        }
        let Some((owner, name)) = action.split_once(':') else {
            return Err(invalid("audience.action", "invalid"));
        };
        let valid_name = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric());
        let own = owner == producer
            || (producer == "core" && owner == "admin")
            || also.iter().any(|a| a == action);
        if !valid_name || !own {
            return Err(invalid("audience.action", "not_own"));
        }
        Ok(Self::Permission {
            action: action.to_string(),
            resource: resource.to_string(),
        })
    }

    /// Whoever may do every one of `all`, each checked as
    /// [`Self::checked_also`]; duplicates dropped; a single one left is a
    /// plain [`Self::Permission`].
    pub fn all_of(producer: &str, all: &[(&str, &str)], also: &[String]) -> Result<Self, Invalid> {
        if all.is_empty() || all.len() > ALL_OF_MAX {
            return Err(invalid("audience.all", "length"));
        }
        let mut out: Vec<(String, String)> = Vec::with_capacity(all.len());
        for (action, resource) in all {
            let Self::Permission { action, resource } =
                Self::checked_also(producer, action, resource, also)?
            else {
                return Err(invalid("audience.all", "invalid"));
            };
            if !out.iter().any(|(a, r)| *a == action && *r == resource) {
                out.push((action, resource));
            }
        }
        if out.len() == 1 {
            let (action, resource) = out.remove(0);
            return Ok(Self::Permission { action, resource });
        }
        Ok(Self::AllOf(out))
    }
}

/// A link of the shell: a path of this installation (`/settings/updates`,
/// `/apps/quality/…`), never another site.
pub fn checked_link(raw: &str) -> Result<String, Invalid> {
    let bad = || invalid("link", "not_a_path");
    if raw.is_empty() || raw.len() > LINK_MAX {
        return Err(invalid("link", "length"));
    }
    let mut chars = raw.chars();
    if chars.next() != Some('/') || matches!(chars.next(), Some('/' | '\\')) {
        return Err(bad());
    }
    if raw
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return Err(bad());
    }
    // `/%2F…` and `/%5C…` read as `//` once decoded by some browsers.
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("/%2f") || lower.starts_with("/%5c") {
        return Err(bad());
    }
    Ok(raw.to_string())
}

/// What a fact's value is, so the bell shows it as such.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FactKind {
    /// Plain text, shown as written.
    #[default]
    Text,
    /// A moment, `YYYY-MM-DDTHH:MM:SSZ` (UTC): the bell shows it in the
    /// page's language and zone, as it shows when a notification started.
    Time,
    /// A path of the shell ([`checked_link`]): the bell offers to open it.
    Link,
}

impl FactKind {
    /// `text`, `time` or `link`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Time => "time",
            Self::Link => "link",
        }
    }

    /// The kind named `raw`.
    pub fn parse(raw: &str) -> Result<Self, Invalid> {
        match raw {
            "text" => Ok(Self::Text),
            "time" => Ok(Self::Time),
            "link" => Ok(Self::Link),
            _ => Err(invalid("facts.kind", "unknown")),
        }
    }
}

/// Whether `s` is a moment as a time fact keeps it:
/// `YYYY-MM-DDTHH:MM:SSZ`, its fields in range.
#[must_use]
pub fn is_fact_time(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 20 {
        return false;
    }
    let shape = b.iter().enumerate().all(|(i, c)| match i {
        4 | 7 => *c == b'-',
        10 => *c == b'T',
        13 | 16 => *c == b':',
        19 => *c == b'Z',
        _ => c.is_ascii_digit(),
    });
    if !shape {
        return false;
    }
    let n = |from: usize, to: usize| s[from..to].parse::<u32>().unwrap_or(u32::MAX);
    (1..=12).contains(&n(5, 7))
        && (1..=31).contains(&n(8, 10))
        && n(11, 13) < 24
        && n(14, 16) < 60
        && n(17, 19) < 61
}

/// One fact a notification lists in the bell ("Desde la versión: 1.4.1"):
/// a label in both languages and a plain value, the same in both; a time
/// or a link when its kind says so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fact {
    pub label: Texts,
    pub value: String,
    pub kind: FactKind,
}

/// Whether `s` reads as markup: an HTML tag (`<b`, `</`, `<!`) or a
/// Markdown link (`](`). The bell shows values as text; a producer that
/// writes markup meant something else.
fn markup(s: &str) -> bool {
    let b = s.as_bytes();
    s.contains("](")
        || b.windows(2)
            .any(|w| w[0] == b'<' && (w[1].is_ascii_alphabetic() || matches!(w[1], b'/' | b'!')))
}

impl Fact {
    /// A fact as written: the label 1 to [`FACT_LABEL_MAX`] characters per
    /// language, one line; the value 1 to [`FACT_VALUE_MAX`], one line, plain
    /// text (no HTML tag, no Markdown link).
    pub fn checked(es: &str, en: &str, value: &str) -> Result<Self, Invalid> {
        let label = Texts::checked(es, en, "facts.label", FACT_LABEL_MAX, false)?;
        let value = value.trim();
        if value.is_empty() {
            return Err(invalid("facts.value", "empty"));
        }
        if value.chars().count() > FACT_VALUE_MAX {
            return Err(invalid("facts.value", "length"));
        }
        if value.chars().any(char::is_control) {
            return Err(invalid("facts.value", "character"));
        }
        if markup(value) {
            return Err(invalid("facts.value", "markup"));
        }
        Ok(Self {
            label,
            value: value.to_string(),
            kind: FactKind::Text,
        })
    }

    /// A fact of `kind`: a text as [`Fact::checked`]; a time
    /// `YYYY-MM-DDTHH:MM:SSZ` ([`is_fact_time`]); a link a path of the
    /// shell ([`checked_link`]).
    pub fn checked_kind(es: &str, en: &str, value: &str, kind: FactKind) -> Result<Self, Invalid> {
        let mut fact = Self::checked(es, en, value)?;
        match kind {
            FactKind::Text => {}
            FactKind::Time if is_fact_time(&fact.value) => {}
            FactKind::Time => return Err(invalid("facts.value", "time")),
            FactKind::Link => {
                checked_link(&fact.value).map_err(|_| invalid("facts.value", "link"))?;
            }
        }
        fact.kind = kind;
        Ok(fact)
    }
}

/// At most [`FACTS_MAX`] facts.
pub fn checked_facts(facts: Vec<Fact>) -> Result<Vec<Fact>, Invalid> {
    if facts.len() > FACTS_MAX {
        return Err(invalid("facts", "length"));
    }
    Ok(facts)
}

/// A value made fit for a fact by its producer (the core's own): control
/// characters as spaces, markup's `<` and `](` defused, at most
/// [`FACT_VALUE_MAX`]. `None` when nothing is left.
#[must_use]
pub fn fact_value(raw: &str) -> Option<String> {
    let clean: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .replace("](", "] (")
        .replace('<', "‹");
    let clean: String = clean.trim().chars().take(FACT_VALUE_MAX).collect();
    let clean = clean.trim();
    (!clean.is_empty()).then(|| clean.to_string())
}

/// What a producer writes under a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationWrite {
    pub key: NotificationKey,
    pub state: NotificationState,
    pub title: Texts,
    pub detail: Option<Texts>,
    pub progress: Option<Progress>,
    pub link: Option<String>,
    /// What the bell lists under it (empty: none).
    pub facts: Vec<Fact>,
    pub audience: Audience,
}

/// An end written onto a notification as it is kept: its state becomes
/// `state` (a finished one), its titles get `title_prefix` in front
/// ("Resuelta: …", cut to [`TITLE_MAX`]) and `facts` are added after its
/// own (up to [`FACTS_MAX`]); its detail, link and audience stay. Nothing
/// happens when the key is not kept, was removed, or is in `state` already
/// (so a repeated end changes nothing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationFinish {
    pub key: NotificationKey,
    pub state: NotificationState,
    pub title_prefix: Texts,
    pub facts: Vec<Fact>,
}

/// A change a producer makes: write a key, end the one kept, or remove it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotificationChange {
    Upsert(Box<NotificationWrite>),
    Finish(Box<NotificationFinish>),
    Remove(NotificationKey),
}

#[cfg(test)]
mod tests;
