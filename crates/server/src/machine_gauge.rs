//! `qd_machine_approved{vm, role}` in the API's metrics (decision
//! 0072, point 4): 1 for each approved or draining machine, so that Grafana
//! knows which machines should report (`machine_silent`). The machines come
//! from their use case (`MachinesService::list`, over the machines port);
//! a pending or retired machine is never a series. Its two labels are the
//! machine's name, an administrator's label checked when it joined, and its
//! role. A machine of role `updater` (the installation's update agent,
//! which runs no collector) is not a series: it never reports, and
//! `machine_silent` would fire for it forever (sdk decision 0027, point 8);
//! its certificate's end is.
//! `qd_machine_certificate_expiry_timestamp_seconds{vm, role}` (decision
//! 0092, point 6) is the end of the same machines' certificate in use, for
//! those that have one.

use std::collections::HashSet;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use auth_gateway::{Machine, MachineRole, MachineState};
use prometheus_client::metrics::family::Family;
use prometheus_client::metrics::gauge::Gauge;
use prometheus_client::registry::Registry;

type Labels = [(&'static str, String); 2];

/// The gauge, and the machines it was last set for.
#[derive(Debug, Clone, Default)]
pub(crate) struct MachineGauge {
    approved: Family<Labels, Gauge>,
    expiry: Family<Labels, Gauge<f64, AtomicU64>>,
    last: Arc<Mutex<HashSet<Labels>>>,
}

impl MachineGauge {
    /// The gauge, registered in the API's `registry`.
    pub(crate) fn register(registry: &mut Registry) -> Self {
        let gauge = Self::default();
        registry.register(
            "qd_machine_approved",
            "1 for each approved or draining machine, by its name and role.",
            gauge.approved.clone(),
        );
        registry.register(
            "qd_machine_certificate_expiry_timestamp_seconds",
            "When each approved or draining machine's certificate in use ends.",
            gauge.expiry.clone(),
        );
        gauge
    }

    /// Every approved or draining machine of `machines` set to 1; a machine
    /// that was and no longer is (retired, renamed away) removed, after the
    /// new ones are set, so a file written meanwhile never lacks one that
    /// stays.
    pub(crate) fn set(&self, machines: &[Machine]) {
        let reporting: Vec<(Labels, Option<SystemTime>, bool)> = machines
            .iter()
            .filter(|m| should_report(m.state))
            .map(|m| {
                let collects = m.role != MachineRole::Updater;
                let labels = [
                    ("vm", m.name.clone()),
                    ("role", m.role.as_str().to_string()),
                ];
                (labels, m.cert_not_after, collects)
            })
            .collect();
        for (labels, not_after, collects) in &reporting {
            if *collects {
                self.approved.get_or_create(labels).set(1);
            } else {
                self.approved.remove(labels);
            }
            match not_after.and_then(|t| t.duration_since(UNIX_EPOCH).ok()) {
                Some(end) => {
                    self.expiry.get_or_create(labels).set(end.as_secs_f64());
                }
                None => {
                    self.expiry.remove(labels);
                }
            }
        }
        let now: HashSet<Labels> = reporting.into_iter().map(|(l, _, _)| l).collect();
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        for gone in last.difference(&now) {
            self.approved.remove(gone);
            self.expiry.remove(gone);
        }
        *last = now;
    }
}

/// Whether a machine in `state` should report its host's metrics: approved,
/// and draining, which still runs (point 4).
fn should_report(state: MachineState) -> bool {
    match state {
        MachineState::Approved | MachineState::Draining => true,
        MachineState::Pending | MachineState::Retired => false,
    }
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use auth_gateway::{Machine, MachineId, MachineRole, MachineState};
    use prometheus_client::registry::Registry;

    use super::MachineGauge;

    fn machine(name: &str, role: MachineRole, state: MachineState) -> Machine {
        Machine {
            id: MachineId::new(format!("id-{name}")),
            name: name.into(),
            role,
            pool: Some("pool-a".into()),
            state,
            version: Some("1.0.0".into()),
            cert_serial: Some("0a1b".into()),
            cert_not_after: None,
            cert_serial_next: None,
            cert_not_after_next: None,
            created_at: SystemTime::UNIX_EPOCH,
            approved_at: None,
            approved_by: None,
            retired_at: None,
            retired_by: None,
            address: None,
            drives: None,
        }
    }

    /// The file's series, as (vm, role), each checked to be the gauge with
    /// exactly those two labels and the value 1.
    fn series(registry: &Registry) -> Vec<(String, String)> {
        let mut text = String::new();
        prometheus_client::encoding::text::encode(&mut text, registry).unwrap();
        let mut found: Vec<_> = logging::metrics::samples(&text)
            .unwrap()
            .into_iter()
            .map(|s| {
                assert_eq!(s.name, "qd_machine_approved", "{s:?}");
                assert_eq!(s.labels.len(), 2, "{s:?}");
                assert!((s.value - 1.0).abs() < f64::EPSILON, "{s:?}");
                let vm = s.label("vm").unwrap().to_string();
                (vm, s.label("role").unwrap().to_string())
            })
            .collect();
        found.sort();
        found
    }

    fn pair(vm: &str, role: &str) -> (String, String) {
        (vm.into(), role.into())
    }

    #[test]
    fn the_file_names_only_approved_and_draining_machines_by_name_and_role() {
        let mut registry = Registry::default();
        let gauge = MachineGauge::register(&mut registry);
        gauge.set(&[
            machine("worker-1", MachineRole::TrinoWorker, MachineState::Approved),
            machine("lake-a", MachineRole::Lake, MachineState::Draining),
            machine("app-1", MachineRole::App, MachineState::Approved),
            machine("worker-2", MachineRole::TrinoWorker, MachineState::Pending),
            machine("replica-1", MachineRole::LakeReplica, MachineState::Retired),
            machine("updater", MachineRole::Updater, MachineState::Approved),
        ]);
        assert_eq!(
            series(&registry),
            [
                pair("app-1", "app"),
                pair("lake-a", "lake"),
                pair("worker-1", "trino-worker")
            ]
        );
    }

    #[test]
    fn a_certificate_end_is_a_series_of_its_machine() {
        let mut registry = Registry::default();
        let gauge = MachineGauge::register(&mut registry);
        let end = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000);
        let mut app = machine("app-1", MachineRole::App, MachineState::Approved);
        app.cert_not_after = Some(end);
        let mut pending = machine("lake-b", MachineRole::Lake, MachineState::Pending);
        pending.cert_not_after = Some(end);
        gauge.set(&[app.clone(), pending]);
        let ends = |registry: &Registry| {
            let mut text = String::new();
            prometheus_client::encoding::text::encode(&mut text, registry).unwrap();
            logging::metrics::samples(&text)
                .unwrap()
                .into_iter()
                .filter(|s| s.name == "qd_machine_certificate_expiry_timestamp_seconds")
                .map(|s| (s.label("vm").unwrap().to_string(), s.value))
                .collect::<Vec<_>>()
        };
        assert_eq!(ends(&registry), [("app-1".to_string(), 1_800_000_000.0)]);
        app.state = MachineState::Retired;
        gauge.set(&[app]);
        assert!(ends(&registry).is_empty());
    }

    #[test]
    fn a_machine_no_longer_approved_leaves_the_file() {
        let mut registry = Registry::default();
        let gauge = MachineGauge::register(&mut registry);
        gauge.set(&[
            machine("worker-1", MachineRole::TrinoWorker, MachineState::Approved),
            machine("trino-1", MachineRole::TrinoWorker, MachineState::Approved),
        ]);
        gauge.set(&[
            machine("worker-1", MachineRole::TrinoWorker, MachineState::Retired),
            machine("trino-1", MachineRole::TrinoWorker, MachineState::Draining),
        ]);
        assert_eq!(series(&registry), [pair("trino-1", "trino-worker")]);
        gauge.set(&[]);
        assert!(series(&registry).is_empty());
    }
}
