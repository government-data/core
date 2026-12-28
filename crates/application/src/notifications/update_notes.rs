//! The core's first producer of notifications (decision 0113): the
//! platform's updates, from what the agent reports. An update under way is
//! `running` under `core:update:<version>`, its phases as stages; its
//! outcome ends that same row (`done` or `failed`, a postponement a
//! `notice`); a new version offered is a `notice` under
//! `core:update-available:<version>`, removed once it is installed. Who
//! sees them: whoever may manage updates (`admin:ManageUpdates`, the
//! administrators included). They are written in the transaction that keeps
//! the report.

use chrono::{DateTime, Utc};
use domain::notifications::{
    fact_value, Audience, Fact, FactKind, NotificationChange, NotificationKey, NotificationState,
    NotificationWrite, Progress, Texts, DETAIL_MAX,
};
use texts::Language;

use crate::updates::DaemonReport;

/// Where every update notification leads.
pub const UPDATES_PAGE: &str = "/settings/updates";

/// The phases of an update going forward, in order (`n of m`).
const FORWARD: [(&str, &str); 4] = [
    ("draining", "draining"),
    ("backing_up", "backingUp"),
    ("applying", "applying"),
    ("verifying", "verifying"),
];

/// The phases of an update going back (a stage, no count).
const BACK: [(&str, &str); 2] = [("rolling_back", "rollingBack"), ("restoring", "restoring")];

fn both(key: &str, version: &str) -> Texts {
    let values = [("version", version.to_string())];
    let key = format!("app.notifications.update.{key}");
    Texts {
        es: texts::text_in(Language::Es, &key, &values),
        en: texts::text_in(Language::En, &key, &values),
    }
}

/// The agent's own words (an outcome's detail), the same in both languages:
/// control characters but new lines out, at most [`DETAIL_MAX`].
fn verbatim(text: &str) -> Option<Texts> {
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
        .take(DETAIL_MAX)
        .collect();
    let clean = clean.trim();
    (!clean.is_empty()).then(|| Texts {
        es: clean.to_string(),
        en: clean.to_string(),
    })
}

/// A fact labelled by `app.notifications.update.<label>`, when `value` has
/// something to say.
fn fact(label: &str, value: &str) -> Option<Fact> {
    let value = fact_value(value)?;
    Some(Fact {
        label: label_of(label),
        value,
        kind: FactKind::Text,
    })
}

fn label_of(label: &str) -> Texts {
    let key = format!("app.notifications.update.{label}");
    Texts {
        es: texts::text_in(Language::Es, &key, &[]),
        en: texts::text_in(Language::En, &key, &[]),
    }
}

/// A moment as a time fact (the bell shows it in the reader's zone).
fn at(label: &str, t: DateTime<Utc>) -> Option<Fact> {
    Some(super::time_fact(label_of(label), t))
}

/// An outcome's cause: its detail's first paragraph (the containers' lines
/// follow a blank line).
fn cause(detail: &str) -> &str {
    detail.split("\n\n").next().unwrap_or("")
}

fn audience() -> Audience {
    Audience::Permission {
        action: iam::catalog::MANAGE_UPDATES.to_string(),
        resource: "*".to_string(),
    }
}

fn key(prefix: &str, version: &str) -> Option<NotificationKey> {
    NotificationKey::parse("core", &format!("core:{prefix}:{version}")).ok()
}

fn write(key: NotificationKey, state: NotificationState, title: Texts) -> NotificationWrite {
    NotificationWrite {
        key,
        state,
        title,
        detail: None,
        progress: None,
        link: Some(UPDATES_PAGE.to_string()),
        facts: Vec::new(),
        audience: audience(),
    }
}

/// The update under way, if the report says one is.
fn running(now: &DaemonReport) -> Option<NotificationChange> {
    let version = now.target.as_ref().map(|t| t.version.as_str())?;
    let key = key("update", version)?;
    let progress = if let Some(i) = FORWARD.iter().position(|(p, _)| *p == now.phase) {
        let steps = u32::try_from(FORWARD.len()).unwrap_or(1);
        let step = u32::try_from(i + 1).unwrap_or(1);
        Progress {
            stage: Some(both(FORWARD[i].1, version)),
            step: Some(step),
            steps: Some(steps),
        }
    } else {
        let (_, text) = BACK.iter().find(|(p, _)| *p == now.phase)?;
        Progress {
            stage: Some(both(text, version)),
            step: None,
            steps: None,
        }
    };
    let mut w = write(key, NotificationState::Running, both("running", version));
    w.detail = now.progress.as_deref().and_then(verbatim);
    w.progress = Some(progress);
    w.facts = [
        fact("factFrom", &now.installed),
        fact("factTo", version),
        fact("factPhase", &now.phase),
        now.phase_since.and_then(|t| at("factPhaseSince", t)),
    ]
    .into_iter()
    .flatten()
    .collect();
    Some(NotificationChange::Upsert(Box::new(w)))
}

/// How an attempt ended, when the report brings a new one.
fn outcome(previous: Option<&DaemonReport>, now: &DaemonReport) -> Vec<NotificationChange> {
    let Some(last) = &now.last else {
        return Vec::new();
    };
    let seen = previous
        .and_then(|p| p.last.as_ref())
        .is_some_and(|p| p.key() == last.key());
    let Some(row) = key("update", &last.version).filter(|_| !seen) else {
        return Vec::new();
    };
    let (state, title) = match last.kind.as_str() {
        "updated" => (NotificationState::Done, "updated"),
        "rolled_back" => (NotificationState::Failed, "rolledBack"),
        "restored" => (NotificationState::Failed, "restored"),
        "critical" => (NotificationState::Failed, "critical"),
        "postponed" => (NotificationState::Notice, "postponed"),
        _ => (NotificationState::Failed, "failed"),
    };
    let mut w = write(row, state, both(title, &last.version));
    w.detail = verbatim(&last.detail);
    w.facts = [
        fact("factFrom", &last.from),
        fact("factTo", &last.version),
        at("factEnded", last.at),
        (state != NotificationState::Done)
            .then(|| fact("factReason", cause(&last.detail)))
            .flatten(),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut out = vec![NotificationChange::Upsert(Box::new(w))];
    if state == NotificationState::Done {
        // Installed: what offered it no longer matters.
        out.extend(key("update-available", &last.version).map(NotificationChange::Remove));
    }
    out
}

/// A version offered that the previous report did not offer.
fn available(previous: Option<&DaemonReport>, now: &DaemonReport) -> Option<NotificationChange> {
    let version = now
        .available
        .as_ref()
        .map(|a| a.version.as_str())
        .filter(|v| !v.is_empty())?;
    let before = previous
        .and_then(|p| p.available.as_ref())
        .map(|a| a.version.as_str());
    if before == Some(version) {
        return None;
    }
    let mut w = write(
        key("update-available", version)?,
        NotificationState::Notice,
        both("available", version),
    );
    w.detail = Some(both("availableDetail", version));
    w.facts = [
        fact("factInstalled", &now.installed),
        fact("factTo", version),
    ]
    .into_iter()
    .flatten()
    .collect();
    Some(NotificationChange::Upsert(Box::new(w)))
}

/// What a report changes in the updates' notifications, against the report
/// kept before it. An update's running row is written on every report
/// while it runs (identical writes change nothing); outcomes and offers
/// only when new, so a finished notification gone by age does not come
/// back with the next report.
#[must_use]
pub fn update_notifications(
    previous: Option<&DaemonReport>,
    now: &DaemonReport,
) -> Vec<NotificationChange> {
    let mut out = Vec::new();
    // The outcome first: a report that ends one attempt and starts another
    // leaves the new one running.
    out.extend(outcome(previous, now));
    out.extend(running(now));
    out.extend(available(previous, now));
    out
}

/// [`update_notifications`] against the report kept before, as stored
/// (read leniently: one not understood counts as none).
#[must_use]
pub fn report_notifications(
    kept: Option<&(serde_json::Value, chrono::DateTime<chrono::Utc>)>,
    now: &DaemonReport,
) -> Vec<NotificationChange> {
    let previous: Option<DaemonReport> =
        kept.and_then(|(r, _)| serde_json::from_value(r.clone()).ok());
    update_notifications(previous.as_ref(), now)
}

#[cfg(test)]
#[path = "update_notes_tests.rs"]
mod tests;
