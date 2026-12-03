//! The agent's metrics file (decision 0071, point 8: "Are its certificates
//! renewing?"): `qd_node_renewals_total` by result, one of
//! [`Renewal::ALL`] (recoveries of an expired certificate too, core decision
//! 0099), `qd_node_certificate_expiry_timestamp_seconds`, when the
//! certificate in use ends (0 before the machine has one), and
//! `qd_node_certificate_seconds_left`, how long it has left (negative once
//! it expired, NaN before there is one; Grafana alerts under 6 hours,
//! decision 0099 point 5), written to
//! `/run/qd-metrics/node-agent.prom` every 15 seconds (`logging::metrics`)
//! and served on `QD_METRICS_ADDR` (decision 0102: `logging::metrics::port`,
//! mutual TLS with the machine's own certificate from `QD_AGENT_DIR`,
//! unless `QD_METRICS_TLS_DIR` names another directory or `off`).
//! The agent is told of each renewal through its port
//! ([`crate::ports::Renewals`]); the date is read from its files before each
//! write. No name, serial or key is a label.

use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use logging::metrics::MetricsFile;
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use prometheus_client::metrics::gauge::Gauge;
use prometheus_client::registry::Registry;

use crate::ports::{Renewal, Renewals};
use crate::store::FileStore;

type ByResult = Family<[(&'static str, &'static str); 1], Counter>;

/// The agent's metrics.
#[derive(Debug, Clone, Default)]
pub struct NodeMetrics {
    renewals: ByResult,
    expiry: Gauge<f64, AtomicU64>,
    left: Gauge<f64, AtomicU64>,
}

impl NodeMetrics {
    /// All, registered in `registry`; every result starts at 0, the time
    /// left at NaN.
    pub fn register(registry: &mut Registry) -> Self {
        let metrics = Self::default();
        metrics.left.set(f64::NAN);
        for how in Renewal::ALL {
            drop(metrics.renewals.get_or_create(&[("result", how.as_str())]));
        }
        registry.register(
            "qd_node_renewals",
            "Renewals of this machine's certificate, by how they ended.",
            metrics.renewals.clone(),
        );
        registry.register(
            "qd_node_certificate_expiry_timestamp_seconds",
            "When the certificate in use ends, in seconds since 1970; 0 before there is one.",
            metrics.expiry.clone(),
        );
        registry.register(
            "qd_node_certificate_seconds_left",
            "How long the certificate in use has left, in seconds; negative once it expired.",
            metrics.left.clone(),
        );
        metrics
    }

    /// The end of the certificate in `store`, if there is one to read.
    pub fn read_expiry(&self, store: &FileStore) {
        self.read_expiry_at(store, SystemTime::now());
    }

    /// The end of the certificate in `store`, and what it has left at `now`.
    pub fn read_expiry_at(&self, store: &FileStore, now: SystemTime) {
        let Ok(Some(current)) = store.current() else {
            return;
        };
        let Ok(validity) = current.validity() else {
            return;
        };
        if let Ok(since) = validity.not_after.duration_since(UNIX_EPOCH) {
            self.expiry.set(since.as_secs_f64());
        }
        let left = match validity.not_after.duration_since(now) {
            Ok(left) => left.as_secs_f64(),
            Err(ago) => -ago.duration().as_secs_f64(),
        };
        self.left.set(left);
    }

    /// The metrics, their file written from now on (unless
    /// `QD_METRICS_DIR` is `off`) and their port opened (when
    /// `QD_METRICS_ADDR` is set), the date read from `store` before each
    /// write or answer.
    pub fn start(store: FileStore) -> Arc<Self> {
        let tls = PathBuf::from(store.dir());
        let dir = logging::metrics::dir_from_env();
        let (metrics, file) = Self::file(
            store,
            dir.clone()
                .unwrap_or_else(|| logging::metrics::DEFAULT_DIR.into()),
        );
        let file = Arc::new(file);
        if dir.is_some() {
            tracing::info!(file = %file.path().display(), "metrics file");
            file.clone().spawn_shared();
        }
        logging::metrics::port::spawn_logged(file, tls);
        metrics
    }

    /// The metrics and what renders them (its file in `dir`), the date
    /// read from `store` first.
    pub fn file(store: FileStore, dir: PathBuf) -> (Arc<Self>, MetricsFile) {
        let mut registry = Registry::default();
        let metrics = Arc::new(Self::register(&mut registry));
        let reading = metrics.clone();
        let file = MetricsFile::new(crate::SERVICE, dir, registry)
            .with_refresh(move || reading.read_expiry(&store));
        (metrics, file)
    }
}

impl Renewals for NodeMetrics {
    fn renewed(&self, how: Renewal) {
        self.renewals
            .get_or_create(&[("result", how.as_str())])
            .inc();
    }
}

#[cfg(test)]
mod tests;
