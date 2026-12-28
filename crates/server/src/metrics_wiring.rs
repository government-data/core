//! The API's metrics (decision 0071, points 8 and 9): the requests by
//! route template (`http_kit::metrics`), the approved machines and their
//! certificates (`crate::machine_gauge`, decisions 0072 and 0092) and
//! clocks (2026-12-24), Grafana's
//! alerts of no known machine ([`unknown_alerts`]), and the process's CPU
//! and memory, served on `QD_METRICS_ADDR` when set (`crate::metrics_port`,
//! decisions 0093 and 0102; no metrics file). The quality module's queue
//! and health figures are its own (decision 0107). No use case or domain
//! type sees any of it: the counting is in the middleware and here.

use std::sync::{Arc, LazyLock};

use api::machines::alerts::UnknownAlerts;
use application::{MachinesService, UpdatesService};
use http_kit::metrics::HttpMetrics;
use logging::metrics::{Metrics, EVERY};
use prometheus_client::metrics::counter::Counter;
use prometheus_client::registry::Registry;

use crate::machine_gauge::MachineGauge;

/// The `service` of the process's series, as its log lines'.
const SERVICE: &str = "api";

/// `qd_machine_alerts_unknown_total` (decision 0072, point 11): the alerts
/// Grafana delivered of a machine unknown or retired. One per process, as
/// the registry: the alerts route counts into it ([`unknown_alerts`]) and
/// [`start`] registers it.
static UNKNOWN_ALERTS: LazyLock<Counter> = LazyLock::new(Counter::default);

/// What the alerts route counts its left-out alerts with.
pub(crate) fn unknown_alerts() -> UnknownAlerts {
    UnknownAlerts::new(|n| {
        UNKNOWN_ALERTS.inc_by(n);
    })
}

/// The registry with the request metrics and the machines' gauges, its
/// port opened (when `QD_METRICS_ADDR` is set), and the gauges read from
/// the machines every 15 seconds. Returns what the router's middleware
/// counts with.
pub(crate) fn start(machines: MachinesService, updates: UpdatesService) -> HttpMetrics {
    let mut registry = Registry::default();
    registry.register(
        "qd_machine_alerts_unknown",
        "Alerts Grafana delivered of a machine unknown or retired.",
        UNKNOWN_ALERTS.clone(),
    );
    let http = HttpMetrics::register(&mut registry);
    let approved = MachineGauge::register(&mut registry);
    let served = Arc::new(Metrics::new(SERVICE, registry));
    // Its port, when QD_METRICS_ADDR names one.
    crate::metrics_port::spawn(served);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(EVERY);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut machines_failing = false;
        loop {
            interval.tick().await;
            // The installation's machines. Once until it works again.
            match machines.list().await {
                Ok(list) => {
                    approved.set(&list);
                    approved.set_clocks(&list, &updates.clocks());
                    machines_failing = false;
                }
                Err(e) => {
                    if !machines_failing {
                        tracing::warn!("metrics: reading the machines: {e:?}");
                    }
                    machines_failing = true;
                }
            }
        }
    });
    http
}
