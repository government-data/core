use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::json;

use super::*;

const T0: u64 = 1_800_000_000;

fn time(secs: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
}

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn skew(firing: bool, severity: &str) -> DeliveredAlert {
    DeliveredAlert {
        firing,
        labels: map(&[
            ("alertname", "clock_skew"),
            ("qd_alert", "clock_skew"),
            ("severity", severity),
            ("vm", "lake-1"),
            ("grafana_folder", "Government Data"),
        ]),
        fingerprint: "6a1b2c3d4e5f6789".into(),
        starts_at: time(T0),
        values: json!({"A": -5.0312, "C": 1}).as_object().cloned().unwrap(),
        annotations: map(&[
            (
                "summary_es",
                "El reloj de lake-1 difiere -5.0 s del del maestro",
            ),
            (
                "summary_en",
                "The clock of lake-1 is -5.0 s off the master's",
            ),
        ]),
        generator_url: Some(
            "https://qd.test/grafana/alerting/grafana/qd-clock-skew/view?orgId=1".into(),
        ),
        ends_at: Some(time(T0 + 600)),
    }
}

fn upsert(change: Option<NotificationChange>) -> NotificationWrite {
    match change {
        Some(NotificationChange::Upsert(w)) => *w,
        other => panic!("an upsert: {other:?}"),
    }
}

fn fact_of<'a>(w: &'a NotificationWrite, en: &str) -> Option<&'a str> {
    w.facts
        .iter()
        .find(|f| f.label.en == en)
        .map(|f| f.value.as_str())
}

#[test]
fn the_key_is_the_rule_and_grafanas_fingerprint() {
    let a = skew(true, "warning");
    let key = alert_key(&a).unwrap();
    assert_eq!(key.as_str(), "core:alert:clock_skew:6a1b2c3d4e5f6789");
    assert_eq!(key.producer(), "core");
    // The same instance resolving has the same key.
    assert_eq!(alert_key(&skew(false, "warning")).unwrap(), key);
    // A rule name with other characters still makes a key.
    let mut odd = a.clone();
    odd.labels
        .insert("alertname".into(), "Disk low / árbol".into());
    let odd = alert_key(&odd).unwrap();
    assert_eq!(odd.as_str(), "core:alert:Disk_low____rbol:6a1b2c3d4e5f6789");
}

#[test]
fn a_firing_alert_is_a_notice_for_the_administrators_with_its_facts_and_rule_link() {
    let w = upsert(alert_notification(
        &skew(true, "warning"),
        true,
        time(T0 + 60),
    ));
    assert_eq!(w.state, NotificationState::Notice);
    assert_eq!(w.audience, Audience::Admin);
    assert_eq!(
        w.title.es,
        "El reloj de lake-1 difiere -5.0 s del del maestro"
    );
    assert_eq!(w.title.en, "The clock of lake-1 is -5.0 s off the master's");
    assert_eq!(w.detail, None, "the whole summary fits the title");
    assert_eq!(w.progress, None);
    assert_eq!(
        w.link.as_deref(),
        Some("/apps/observability/alerting/grafana/qd-clock-skew/view")
    );
    assert_eq!(fact_of(&w, "Machine"), Some("lake-1"));
    assert_eq!(fact_of(&w, "Measured value"), Some("-5.031"));
    assert_eq!(fact_of(&w, "Firing since"), Some("2027-01-15T08:00:00Z"));
    let since = w
        .facts
        .iter()
        .find(|f| f.label.en == "Firing since")
        .unwrap();
    assert_eq!(since.kind, FactKind::Time, "shown in the reader's zone");
    assert!(
        w.facts.iter().all(|f| f.label.en != "grafana_folder"),
        "only the labels it knows"
    );
    assert_eq!(w.facts[0].label.es, "Máquina", "both languages");
}

#[test]
fn a_critical_alert_is_failed() {
    let w = upsert(alert_notification(&skew(true, "critical"), true, time(T0)));
    assert_eq!(w.state, NotificationState::Failed);
}

#[test]
fn repeats_write_the_same_notification() {
    let a = skew(true, "warning");
    assert_eq!(
        alert_notification(&a, true, time(T0 + 60)),
        alert_notification(&a, true, time(T0 + 12 * 3600)),
        "the time it arrives is not in it: a repeat changes nothing"
    );
}

#[test]
fn a_cut_failed_names_its_dataset_and_cut_a_long_summary_goes_whole_to_the_detail() {
    let mut a = skew(true, "warning");
    a.labels = map(&[
        ("alertname", "cut_failed"),
        ("qd_alert", "cut_failed"),
        ("severity", "warning"),
        ("vm", "qd-master"),
        ("dataset", "asesores"),
        ("cut", "2026-12-24"),
        ("error", "statement_failed"),
    ]);
    let long = format!("Falló el corte 2026-12-24 de asesores: {}", "x".repeat(300));
    a.annotations = map(&[("summary_es", &long), ("summary_en", "The cut failed")]);
    let w = upsert(alert_notification(&a, true, time(T0)));
    assert_eq!(w.title.es.chars().count(), TITLE_MAX);
    assert!(w.title.es.ends_with('…'));
    assert_eq!(w.title.en, "The cut failed");
    let detail = w.detail.as_ref().unwrap();
    assert_eq!(detail.es, long.as_str());
    assert_eq!(fact_of(&w, "Dataset"), Some("asesores"));
    assert_eq!(fact_of(&w, "Cut"), Some("2026-12-24"));
    assert_eq!(fact_of(&w, "Error"), Some("statement_failed"));
}

#[test]
fn with_no_summary_the_title_is_the_rule_and_unevaluated_rules_say_so() {
    let mut a = skew(true, "warning");
    a.annotations.clear();
    let w = upsert(alert_notification(&a, true, time(T0)));
    assert_eq!(w.title.es, "Alerta clock_skew");
    assert_eq!(w.title.en, "Alert clock_skew");

    let mut e = skew(true, "warning");
    e.labels
        .insert("alertname".into(), "DatasourceError".into());
    e.labels.insert("rulename".into(), "disk_low".into());
    e.labels.remove("vm");
    e.annotations
        .insert("Error".into(), "failed to query Mimir".into());
    let w = upsert(alert_notification(&e, true, time(T0)));
    assert_eq!(w.title.en, "The rule disk_low could not be evaluated");
    assert_eq!(w.detail.as_ref().unwrap().en, "failed to query Mimir");
    assert_eq!(fact_of(&w, "Rule"), Some("disk_low"));
}

#[test]
fn a_resolved_alert_ends_the_kept_one_with_its_time() {
    let change = alert_notification(&skew(false, "warning"), true, time(T0 + 700));
    let Some(NotificationChange::Finish(end)) = change else {
        panic!("an end: {change:?}");
    };
    assert_eq!(end.key.as_str(), "core:alert:clock_skew:6a1b2c3d4e5f6789");
    assert_eq!(end.state, NotificationState::Done);
    assert_eq!(end.title_prefix.es, "Resuelta: ");
    assert_eq!(end.title_prefix.en, "Resolved: ");
    assert_eq!(end.facts.len(), 1);
    assert_eq!(end.facts[0].label.en, "Resolved at");
    assert_eq!(
        end.facts[0].value, "2027-01-15T08:10:00Z",
        "Grafana's endsAt"
    );
    // Not kept by the machines' table: the end is still written (a no-op
    // when nothing was notified).
    assert!(alert_notification(&skew(false, "warning"), false, time(T0)).is_some());
    // No endsAt: the time it arrived.
    let mut a = skew(false, "warning");
    a.ends_at = None;
    let Some(NotificationChange::Finish(end)) = alert_notification(&a, true, time(T0 + 900)) else {
        panic!("an end");
    };
    assert_eq!(end.facts[0].value, "2027-01-15T08:15:00Z");
}

#[test]
fn the_heartbeat_and_a_firing_alert_left_out_write_nothing() {
    let mut hb = skew(true, "warning");
    hb.labels
        .insert("qd_alert".into(), "alerting_heartbeat".into());
    assert_eq!(alert_notification(&hb, true, time(T0)), None);
    hb.firing = false;
    assert_eq!(alert_notification(&hb, true, time(T0)), None);
    assert_eq!(
        alert_notification(&skew(true, "warning"), false, time(T0)),
        None
    );
}

#[test]
fn a_rule_link_is_taken_only_from_a_rule_page() {
    for (url, link) in [
        (
            "https://qd.test/grafana/alerting/grafana/qd-disk-low/view?orgId=1",
            Some("/apps/observability/alerting/grafana/qd-disk-low/view"),
        ),
        ("https://qd.test/grafana/alerting/list", None),
        ("https://qd.test/grafana/alerting/grafana/../x/view", None),
        ("https://qd.test/grafana/alerting/grafana/a%2Fb/view", None),
        ("", None),
    ] {
        assert_eq!(rule_link(Some(url)).as_deref(), link, "{url}");
    }
    assert_eq!(rule_link(None), None);
}

#[test]
fn facts_stay_within_the_contract() {
    let mut a = skew(true, "warning");
    for (label, _) in LABEL_FACTS {
        a.labels.insert(label.into(), format!("<b>{label}</b>"));
    }
    let w = upsert(alert_notification(&a, true, time(T0)));
    assert!(w.facts.len() < FACTS_MAX, "room for the resolution");
    for f in &w.facts {
        Fact::checked(&f.label.es, &f.label.en, &f.value).expect("a valid fact");
    }
}

#[test]
fn the_clock_s_scraping_job_is_not_a_fact_but_trino_s_node_is() {
    let mut a = skew(true, "warning");
    a.labels.insert("job".into(), "api".into());
    let w = upsert(alert_notification(&a, true, time(T0)));
    assert!(w.facts.iter().all(|f| f.value != "api"), "{:?}", w.facts);
    a.labels
        .insert("alertname".into(), "trino_heap_high".into());
    a.labels.insert("job".into(), "worker".into());
    let w = upsert(alert_notification(&a, true, time(T0)));
    assert_eq!(fact_of(&w, "Trino node"), Some("worker"));
}

#[test]
fn quality_s_alerts_lead_to_quality_s_pages_grafana_a_link_fact() {
    let mut a = skew(true, "warning");
    a.labels = map(&[
        ("alertname", "cut_failed"),
        ("dataset", "clientes_naturales"),
        ("cut", "2026-12-24"),
    ]);
    let w = upsert(alert_notification(&a, true, time(T0)));
    assert_eq!(
        w.link.as_deref(),
        Some("/apps/quality?runs=clientes_naturales")
    );
    let grafana = w.facts.iter().find(|f| f.kind == FactKind::Link).unwrap();
    assert_eq!(
        grafana.value,
        "/apps/observability/alerting/grafana/qd-clock-skew/view"
    );
    assert_eq!(grafana.label.en, "Rule in Grafana");
    a.labels = map(&[("alertname", "load_anomaly"), ("source", "sqlserver")]);
    let w = upsert(alert_notification(&a, true, time(T0)));
    assert_eq!(
        w.link.as_deref(),
        Some("/apps/quality/sources/sqlserver/monitoring")
    );
    // A name that is no path part keeps Grafana's page.
    a.labels = map(&[("alertname", "load_anomaly"), ("source", "../x")]);
    let w = upsert(alert_notification(&a, true, time(T0)));
    assert_eq!(
        w.link.as_deref(),
        Some("/apps/observability/alerting/grafana/qd-clock-skew/view")
    );
}
