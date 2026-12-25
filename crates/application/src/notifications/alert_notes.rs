//! Grafana's alerts in the bell (decision 0113, slice 2): every alert
//! instance Grafana delivers to `POST /internal/machines/alerts` is one
//! notification for the administrators, written in the transaction that
//! keeps the delivery's rows.
//!
//! - Key `core:alert:<rule>:<fingerprint>`: the rule's name (Grafana's
//!   `alertname`, the rule's title) and Grafana's fingerprint of the
//!   instance's labels, the same while it fires and when it resolves.
//! - Firing: `failed` for a `critical` alert, `notice` for any other (a
//!   firing alert is a condition, not an operation: never `running`). Title
//!   the rule's `summary_es` / `summary_en` annotation (cut to the title's
//!   length, the whole text then the detail); a rule Grafana could not
//!   evaluate (`DatasourceError`, `DatasourceNoData`) says so, its error
//!   the detail; with no summary, "Alerta <rule>". Facts from the labels
//!   (machine, container, dataset, cut, source, table…; `job` only for
//!   Trino's rules, as its node), the measured value and since when it
//!   fires (a time fact: shown in the reader's zone). Link: the rule's page
//!   in Grafana, from the alert's `generatorURL`; for the quality module's
//!   `cut_failed`, `load_anomaly` and `file_structure_changed` its own page
//!   (the dataset's runs, the source's monitoring or sets), Grafana's then
//!   a link fact.
//! - Resolved: the kept row ends (`done`), its titles prefixed "Resuelta: "
//!   / "Resolved: ", a fact with the resolution time; kept 3 days. A
//!   resolution of an alert never notified writes nothing.
//! - The heartbeat writes none. A firing alert the machines' table leaves
//!   out (an unknown or retired machine) writes none either.
//!
//! Grafana repeats a firing alert every repeat interval: the same write
//! again changes nothing (no event, no new age).

use std::time::SystemTime;

use auth_gateway::ALERTING_HEARTBEAT;
use chrono::{DateTime, Utc};
use domain::notifications::{
    checked_link, fact_value, Audience, Fact, FactKind, NotificationChange, NotificationFinish,
    NotificationKey, NotificationState, NotificationWrite, Texts, DETAIL_MAX, FACTS_MAX, TITLE_MAX,
};
use serde_json::Value;
use texts::Language;

use crate::machines::DeliveredAlert;

/// Every alert's key starts so.
pub const ALERT_KEY_PREFIX: &str = "core:alert:";

/// The alerts Grafana makes itself when it cannot evaluate a rule.
const UNEVALUATED: [(&str, &str); 2] = [
    ("DatasourceError", "unevaluated"),
    ("DatasourceNoData", "noData"),
];

/// The labels shown as facts, in order, with their label's text.
const LABEL_FACTS: [(&str, &str); 18] = [
    ("vm", "factMachine"),
    ("container", "factContainer"),
    ("dataset", "factDataset"),
    ("cut", "factCut"),
    ("source", "factSource"),
    ("table", "factTable"),
    ("file", "factFile"),
    ("series", "factSeries"),
    ("engine", "factEngine"),
    ("line", "factLine"),
    ("job", "factTrinoNode"),
    ("mountpoint", "factPath"),
    ("device", "factDevice"),
    ("drive", "factDrive"),
    ("campaign", "factCampaign"),
    ("reason", "factReason"),
    ("error", "factError"),
    ("rulename", "factRule"),
];

/// Room left for the measured value, the start, the rule in Grafana and
/// the resolution.
const LABEL_FACTS_MAX: usize = FACTS_MAX - 4;

fn text(key: &str, values: &[(&str, String)]) -> Texts {
    let key = format!("app.notifications.alert.{key}");
    Texts {
        es: texts::text_in(Language::Es, &key, values),
        en: texts::text_in(Language::En, &key, values),
    }
}

fn fact(label: &str, value: &str) -> Option<Fact> {
    Some(Fact {
        label: text(label, &[]),
        value: fact_value(value)?,
        kind: FactKind::Text,
    })
}

/// A moment as a time fact: the bell shows it in the reader's language
/// and zone, as every other time it shows.
fn at(label: &str, t: SystemTime) -> Fact {
    super::time_fact(text(label, &[]), DateTime::<Utc>::from(t))
}

/// The label a rule's `job` means something under: Trino's node
/// (`coordinator`, `worker`) in Trino's rules; elsewhere it is the
/// scraping job (`api` for the clock's offset), which says nothing to a
/// reader.
fn job_fact(rule: &str, job: &str) -> Option<Fact> {
    rule.starts_with("trino_")
        .then(|| fact("factTrinoNode", job))
        .flatten()
}

/// Where an alert of the quality module's leads in its own pages: a cut
/// that failed to the dataset's runs, an odd load and a changed file to
/// the source's pages. `None`: the rule's page in Grafana.
fn quality_link(rule: &str, labels: &std::collections::BTreeMap<String, String>) -> Option<String> {
    let part = |name: &str| {
        labels
            .get(name)
            .filter(|v| {
                !v.is_empty()
                    && v.len() <= 120
                    && v.chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            })
            .cloned()
    };
    let path = match rule {
        "cut_failed" => format!("/apps/quality?runs={}", part("dataset")?),
        "load_anomaly" => format!("/apps/quality/sources/{}/monitoring", part("source")?),
        "file_structure_changed" => {
            format!(
                "/apps/quality/sources/{}/files?tab=conjuntos",
                part("source")?
            )
        }
        _ => return None,
    };
    checked_link(&path).ok()
}

/// `raw` made one paragraph of plain text: control characters as spaces,
/// trimmed.
fn clean(raw: &str) -> String {
    raw.chars()
        .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

/// At most `max` characters, an ellipsis when cut.
fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max - 1).collect();
    out = out.trim_end().to_string();
    out.push('…');
    out
}

/// The rule's name as a key takes it: `[A-Za-z0-9._~-]`, others `_`, at
/// most 64.
fn rule_part(rule: &str) -> String {
    let part: String = rule
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._~-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    if part.is_empty() {
        "alert".to_string()
    } else {
        part
    }
}

/// The notification's key for `alert`.
#[must_use]
pub fn alert_key(alert: &DeliveredAlert) -> Option<NotificationKey> {
    let rule = alert.labels.get("alertname").map_or("", String::as_str);
    let raw = format!(
        "{ALERT_KEY_PREFIX}{}:{}",
        rule_part(rule),
        alert.fingerprint
    );
    NotificationKey::parse("core", &raw).ok()
}

/// The rule's page in Grafana, in the shell's frame, from the alert's
/// `generatorURL` (`…/alerting/grafana/<uid>/view…`).
fn rule_link(generator_url: Option<&str>) -> Option<String> {
    let url = generator_url?;
    let (_, rest) = url.split_once("/alerting/grafana/")?;
    let uid = rest.split(['/', '?', '#']).next()?;
    let ok = !uid.is_empty()
        && uid.len() <= 40
        && uid
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !ok {
        return None;
    }
    checked_link(&format!("/apps/observability/alerting/grafana/{uid}/view")).ok()
}

/// A number as a fact shows it: whole, or with up to three decimals.
fn number(v: &Value) -> Option<String> {
    let n = v.as_f64()?;
    if !n.is_finite() {
        return None;
    }
    if n.fract() == 0.0 && n.abs() < 1e15 {
        return Some(format!("{n:.0}"));
    }
    let s = format!("{n:.3}");
    Some(s.trim_end_matches('0').trim_end_matches('.').to_string())
}

/// The title and detail of a firing alert.
fn title_and_detail(alert: &DeliveredAlert, rule: &str) -> (Texts, Option<Texts>) {
    let annotation = |name: &str| {
        alert
            .annotations
            .get(name)
            .map(|v| clean(v))
            .filter(|v| !v.is_empty())
    };
    if let Some((_, key)) = UNEVALUATED.iter().find(|(name, _)| *name == rule) {
        let rule_name = alert
            .labels
            .get("rulename")
            .map_or_else(|| rule.to_string(), Clone::clone);
        let title = text(key, &[("rule", cut(&rule_name, 120))]);
        let detail = annotation("Error").map(|e| {
            let e = cut(&e, DETAIL_MAX);
            Texts {
                es: e.clone(),
                en: e,
            }
        });
        return (title, detail);
    }
    let (es, en) = match (annotation("summary_es"), annotation("summary_en")) {
        (Some(es), Some(en)) => (es, en),
        (Some(one), None) | (None, Some(one)) => (one.clone(), one),
        (None, None) => {
            let summary = annotation("summary");
            match summary {
                Some(s) => (s.clone(), s),
                None => return (text("title", &[("rule", cut(rule, 120))]), None),
            }
        }
    };
    let title = Texts {
        es: cut(&es.replace('\n', " "), TITLE_MAX),
        en: cut(&en.replace('\n', " "), TITLE_MAX),
    };
    let whole = title.es == es && title.en == en;
    let detail = (!whole).then(|| Texts {
        es: cut(&es, DETAIL_MAX),
        en: cut(&en, DETAIL_MAX),
    });
    (title, detail)
}

/// What a firing alert shows.
fn firing(alert: &DeliveredAlert, key: NotificationKey) -> NotificationChange {
    let rule = alert.labels.get("alertname").map_or("", String::as_str);
    let (title, detail) = title_and_detail(alert, rule);
    let critical = alert.labels.get("severity").map(String::as_str) == Some("critical");
    let mut facts: Vec<Fact> = LABEL_FACTS
        .iter()
        .filter_map(|(label, text)| {
            let value = alert.labels.get(*label)?;
            if *label == "job" {
                return job_fact(rule, value);
            }
            fact(text, value)
        })
        .take(LABEL_FACTS_MAX)
        .collect();
    facts.extend(
        alert
            .values
            .get("A")
            .and_then(number)
            .and_then(|v| fact("factValue", &v)),
    );
    facts.push(at("factSince", alert.starts_at));
    let grafana = rule_link(alert.generator_url.as_deref());
    let link = match quality_link(rule, &alert.labels) {
        Some(own) => {
            // The rule's page in Grafana stays one click away.
            facts.extend(grafana.map(|g| Fact {
                label: text("factGrafana", &[]),
                value: g,
                kind: FactKind::Link,
            }));
            Some(own)
        }
        None => grafana,
    };
    NotificationChange::Upsert(Box::new(NotificationWrite {
        key,
        state: if critical {
            NotificationState::Failed
        } else {
            NotificationState::Notice
        },
        title,
        detail,
        progress: None,
        link,
        facts,
        audience: Audience::Admin,
    }))
}

/// What a resolved alert ends.
fn resolved(alert: &DeliveredAlert, key: NotificationKey, now: SystemTime) -> NotificationChange {
    let when = alert
        .ends_at
        .filter(|t| *t > alert.starts_at && *t <= now + std::time::Duration::from_secs(3600))
        .unwrap_or(now);
    let word = text("resolved", &[]);
    NotificationChange::Finish(Box::new(NotificationFinish {
        key,
        state: NotificationState::Done,
        title_prefix: Texts {
            es: format!("{}: ", word.es),
            en: format!("{}: ", word.en),
        },
        facts: vec![at("factResolved", when)],
    }))
}

/// The notification `alert` writes, if any: `kept` says whether the
/// machines' table took it (a firing alert it left out writes none).
#[must_use]
pub fn alert_notification(
    alert: &DeliveredAlert,
    kept: bool,
    now: SystemTime,
) -> Option<NotificationChange> {
    if alert.labels.get("qd_alert").map(String::as_str) == Some(ALERTING_HEARTBEAT) {
        return None;
    }
    let key = alert_key(alert)?;
    if !alert.firing {
        return Some(resolved(alert, key, now));
    }
    kept.then(|| firing(alert, key))
}

#[cfg(test)]
#[path = "alert_notes_tests.rs"]
mod tests;
