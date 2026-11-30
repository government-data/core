//! The machines' series from the module that provides `metrics` version 1
//! (quality-sdk decision 0019 point 6): its URL is built from the
//! capability's properties (`https://<host-prefix>.<internal domain>
//! <query-path>`) each time the charts are read, so a module added,
//! updated or removed changes it without a restart; the core never names
//! the module. No provider: "metrics not available".

use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use application::updates::metrics_url;
use application::UpdatesService;
use async_trait::async_trait;
use auth_gateway::{MachineCharts, MachineSeries, SeriesRange, SeriesUnavailable};

use super::MimirSeries;
use crate::lake_http::LakeClient;

/// Where the series are now: a URL, none (no provider), or why it is not
/// known.
#[async_trait]
pub trait MetricsLocation: Send + Sync {
    async fn metrics_url(&self) -> Result<Option<String>, String>;
}

/// The installed modules' `metrics` provider, in the installation whose
/// internal domain is the `String`.
#[async_trait]
impl MetricsLocation for (UpdatesService, String) {
    async fn metrics_url(&self) -> Result<Option<String>, String> {
        let modules = self.0.installed_modules().await?;
        Ok(metrics_url(&modules, &self.1))
    }
}

/// Where the installed modules say the series are, read with `http`.
pub struct ProvidedSeries {
    location: Arc<dyn MetricsLocation>,
    http: LakeClient,
    /// The reader of the URL last built, kept with its cache.
    current: Mutex<Option<Arc<MimirSeries>>>,
}

impl std::fmt::Debug for ProvidedSeries {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProvidedSeries").finish_non_exhaustive()
    }
}

impl ProvidedSeries {
    /// Reading where `location` says, with `http`.
    pub fn new(location: Arc<dyn MetricsLocation>, http: LakeClient) -> Self {
        Self {
            location,
            http,
            current: Mutex::default(),
        }
    }

    /// The reader of `url`: the one kept if it reads that URL, else a new one.
    fn reader(&self, url: &str) -> Arc<MimirSeries> {
        let mut current = self.current.lock().unwrap_or_else(|e| e.into_inner());
        match current.as_ref() {
            Some(kept) if kept.base == url.trim_end_matches('/') => kept.clone(),
            _ => {
                let made = Arc::new(MimirSeries::new(url, self.http.clone()));
                *current = Some(made.clone());
                made
            }
        }
    }
}

#[async_trait]
impl MachineSeries for ProvidedSeries {
    async fn read(
        &self,
        range: SeriesRange,
        now: SystemTime,
    ) -> Result<MachineCharts, SeriesUnavailable> {
        let url = self.location.metrics_url().await;
        let url = url.map_err(|e| SeriesUnavailable(format!("the installed modules: {e}")))?;
        let Some(url) = url else {
            return Err(SeriesUnavailable("no module provides metrics".into()));
        };
        self.reader(&url).read(range, now).await
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{mimir_up, now};
    use super::*;

    struct At(Mutex<Option<String>>);

    #[async_trait]
    impl MetricsLocation for At {
        async fn metrics_url(&self) -> Result<Option<String>, String> {
            Ok(self.0.lock().unwrap().clone())
        }
    }

    #[tokio::test]
    async fn the_series_follow_the_provider_and_none_is_unavailable() {
        let at = Arc::new(At(Mutex::new(None)));
        let series = ProvidedSeries::new(at.clone(), LakeClient::from(reqwest::Client::new()));
        let none = series.read(SeriesRange::Hour, now()).await;
        assert_eq!(
            none,
            Err(SeriesUnavailable("no module provides metrics".into()))
        );
        let (base, asked) = mimir_up().await;
        *at.0.lock().unwrap() = Some(base.clone());
        assert!(series.read(SeriesRange::Hour, now()).await.is_ok());
        let first = Arc::as_ptr(&series.reader(&base));
        assert_eq!(
            first,
            Arc::as_ptr(&series.reader(&base)),
            "kept with its cache"
        );
        assert!(asked.load(std::sync::atomic::Ordering::SeqCst) > 0);
        *at.0.lock().unwrap() = None;
        assert!(
            series.read(SeriesRange::Hour, now()).await.is_err(),
            "removed"
        );
    }
}
