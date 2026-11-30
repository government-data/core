//! The health metrics' labels against their fixed lists (decision 0071,
//! point 11; decision 0092, point 6).

use prometheus_client::registry::Registry;

use super::{kind_label, run_finished, HealthGauges, Maintenance, QueueRow, STATES};
use crate::queue_ready::KINDS;

fn rendered(registry: &Registry) -> Vec<logging::metrics::Sample> {
    let mut text = String::new();
    prometheus_client::encoding::text::encode(&mut text, registry).unwrap();
    logging::metrics::samples(&text).unwrap()
}

fn row(kind: &str, ready: i64, running: i64) -> QueueRow {
    QueueRow {
        kind: kind.into(),
        ready,
        running,
        ..QueueRow::default()
    }
}

#[test]
fn every_label_comes_from_a_fixed_list() {
    let mut registry = Registry::default();
    let gauges = HealthGauges::register(&mut registry);
    gauges.set_queue(&[
        row("evaluate", 2, 1),
        row("evaluate", 1, 0),
        row("not-a-kind", 5, 5),
    ]);
    gauges.set_maintenance(
        Maintenance {
            last_done: 1_800_000_000.0,
            last_failed: 0.0,
        },
        Maintenance::default(),
    );
    run_finished("maintain", true);
    run_finished("a-new-kind", false);
    let samples = rendered(&registry);
    for s in &samples {
        for (name, value) in &s.labels {
            let allowed = match name.as_str() {
                "kind" => value == "other" || kind_label(value) == value,
                "state" => STATES.contains(&value.as_str()),
                "result" => ["done", "failed"].contains(&value.as_str()),
                "scope" => ["gold", "datasets"].contains(&value.as_str()),
                _ => false,
            };
            assert!(allowed, "{s:?}");
        }
    }
    let queue: Vec<_> = samples
        .iter()
        .filter(|s| s.name == "qd_queue_jobs")
        .collect();
    assert_eq!(queue.len(), KINDS.len() * STATES.len());
    let value = |name: &str, labels: &[(&str, &str)]| {
        samples
            .iter()
            .find(|s| s.name == name && labels.iter().all(|(k, v)| s.label(k) == Some(*v)))
            .map(|s| s.value)
    };
    let ready = value("qd_queue_jobs", &[("kind", "evaluate"), ("state", "ready")]);
    assert_eq!(ready, Some(3.0));
    let running = value(
        "qd_queue_jobs",
        &[("kind", "evaluate"), ("state", "running")],
    );
    assert_eq!(running, Some(1.0));
    let gold = value(
        "qd_lake_maintenance_last_done_timestamp_seconds",
        &[("scope", "gold")],
    );
    assert_eq!(gold, Some(1_800_000_000.0));
    let finished = value(
        "qd_runs_finished_total",
        &[("kind", "maintain"), ("result", "done")],
    );
    assert!(finished.is_some_and(|v| v >= 1.0));
    let other = value(
        "qd_runs_finished_total",
        &[("kind", "other"), ("result", "failed")],
    );
    assert!(other.is_some_and(|v| v >= 1.0));
}

#[test]
fn a_kind_outside_the_lists_is_other() {
    assert_eq!(kind_label("evaluate"), "evaluate");
    assert_eq!(kind_label("backfill"), "backfill");
    assert_eq!(kind_label("dataset-loans"), "other");
}
