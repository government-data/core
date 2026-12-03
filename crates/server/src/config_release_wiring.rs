//! An entity's configuration releases (core decision 0096) over the
//! installation's Dolt catalog and PostgreSQL: the quality module's
//! [`ReleaseCatalog`] on [`DoltSnapshots`], the `updater/v1` side for the
//! API, and the compile check of `main` once per platform version.

use std::sync::Arc;

use infrastructure::catalog_dolt::{DatasetImport, FileConflict, Merged};
use infrastructure::PgPool;
use quality::catalog::{DatasetMapping, DATABASE};
use quality::config_release::flow::{self, Landing, ReleaseCatalog};
use quality::config_release::{Conflict, ReleaseStore, Submission};
use serde_json::{json, Value};

use crate::catalog_wiring::DoltSnapshots;

fn landing(m: Merged) -> Landing {
    match m {
        Merged::Merged(commit) => Landing::Main(commit),
        Merged::Conflicts(tables) => Landing::Conflicts(tables),
        Merged::Stale | Merged::NotFound => Landing::NotFound,
    }
}

fn conflict(c: FileConflict) -> Conflict {
    Conflict {
        dataset: c.dataset,
        file: c.file,
    }
}

#[async_trait::async_trait]
impl ReleaseCatalog for DoltSnapshots {
    async fn mappings(&self) -> Result<Vec<DatasetMapping>, String> {
        let m = self.0.mappings(DATABASE).await.map_err(|e| e.to_string())?;
        Ok(m.into_iter()
            .map(|(dataset, yaml)| DatasetMapping { dataset, yaml })
            .collect())
    }

    async fn files_at(
        &self,
        reference: &str,
        dataset: &str,
    ) -> Result<Option<(String, Vec<(String, String)>)>, String> {
        let files = self
            .0
            .files_at(DATABASE, reference, dataset)
            .await
            .map_err(|e| e.to_string())?;
        Ok(files.map(|f| (f.mapping, f.rules)))
    }

    async fn write_upstream(
        &self,
        s: &Submission,
        author: &str,
        message: &str,
    ) -> Result<String, String> {
        let rules: Vec<Vec<(String, String)>> = s
            .datasets
            .iter()
            .map(|d| {
                d.rules
                    .iter()
                    .map(|r| (r.file.clone(), r.yaml.clone()))
                    .collect()
            })
            .collect();
        let descriptions: Vec<Option<String>> = s
            .datasets
            .iter()
            .map(|d| {
                quality::mapping::Mapping::parse(&d.mapping)
                    .ok()
                    .and_then(|m| m.description)
            })
            .collect();
        let imports: Vec<DatasetImport<'_>> = s
            .datasets
            .iter()
            .zip(&rules)
            .zip(&descriptions)
            .map(|((d, rules), description)| DatasetImport {
                dataset: &d.dataset,
                description: description.as_deref(),
                mapping: &d.mapping,
                rules,
            })
            .collect();
        self.0
            .write_upstream(DATABASE, &imports, author, message)
            .await
            .map_err(|e| e.to_string())
    }

    async fn upstream_to_main(
        &self,
        version: &str,
        author: &str,
        message: &str,
    ) -> Result<Landing, String> {
        let m = self
            .0
            .upstream_to_main(DATABASE, version, author, message)
            .await;
        m.map(landing).map_err(|e| e.to_string())
    }

    async fn release_draft(
        &self,
        version: &str,
        author: &str,
        message: &str,
    ) -> Result<(String, Vec<Conflict>), String> {
        let (commit, conflicts) = self
            .0
            .release_draft(DATABASE, version, author, message)
            .await
            .map_err(|e| e.to_string())?;
        Ok((commit, conflicts.into_iter().map(conflict).collect()))
    }

    async fn resolve(
        &self,
        version: &str,
        dataset: &str,
        file: &str,
        body: Option<&str>,
        author: &str,
    ) -> Result<Option<String>, String> {
        self.0
            .resolve_release_file(DATABASE, version, dataset, file, body, author)
            .await
            .map_err(|e| e.to_string())
    }

    async fn approve(&self, version: &str, author: &str, message: &str) -> Result<Landing, String> {
        let m = self
            .0
            .approve_release(DATABASE, version, author, message)
            .await;
        m.map(landing).map_err(|e| e.to_string())
    }

    async fn discard(&self, version: &str) -> Result<bool, String> {
        let branch = infrastructure::catalog_dolt::release_branch(version);
        self.0
            .discard(DATABASE, &branch)
            .await
            .map_err(|e| e.to_string())
    }

    async fn restore(
        &self,
        version: &str,
        landed: &str,
        author: &str,
    ) -> Result<Option<String>, String> {
        self.0
            .restore_release(DATABASE, version, landed, author)
            .await
            .map_err(|e| e.to_string())
    }
}

/// The `updater/v1` side: the agent's calls on the quality module's flow.
pub(crate) struct Releases {
    catalog: Arc<DoltSnapshots>,
    store: ReleaseStore,
}

impl Releases {
    pub(crate) fn new(catalog: Arc<DoltSnapshots>, pool: &PgPool) -> Self {
        Self {
            catalog,
            store: ReleaseStore::new(pool.clone()),
        }
    }
}

fn failed(e: flow::FlowError) -> String {
    match e {
        flow::FlowError::Refused(code) => code.to_string(),
        flow::FlowError::Unavailable(why) => why,
    }
}

#[async_trait::async_trait]
impl api::updater_v1_configuration::ConfigurationReleases for Releases {
    async fn receive(&self, version: &str, body: Value) -> Result<Value, String> {
        let s: Submission = match serde_json::from_value(body) {
            Ok(s) => s,
            Err(_) => {
                return Ok(json!({ "version": version, "state": "refused",
                                  "reason": "malformed: not a configuration release" }))
            }
        };
        flow::receive(self.catalog.as_ref(), &self.store, version, &s)
            .await
            .map_err(failed)
    }

    async fn overview(&self) -> Result<Value, String> {
        let releases = self.store.list(20).await.map_err(|e| e.to_string())?;
        let check = self.store.last_check().await.map_err(|e| e.to_string())?;
        Ok(json!({ "releases": releases, "compatibility": check }))
    }

    async fn dashboards(&self, version: &str, body: Value) -> Result<bool, String> {
        let sha256 = body["sha256"].as_str().unwrap_or_default().to_string();
        self.store
            .dashboards(version, &sha256, &body)
            .await
            .map_err(|e| e.to_string())
    }
}

/// The agent's `updater/v1/configuration` routes; none without a catalog.
pub(crate) fn routes(
    dolt: &Option<Arc<DoltSnapshots>>,
    pool: &PgPool,
    machines: &application::MachinesService,
    certificates: &auth_gateway::http::client_cert::ClientCertificates,
) -> axum::Router {
    match dolt {
        Some(d) => api::updater_v1_configuration::routes(
            Arc::new(Releases::new(d.clone(), pool)),
            machines.clone(),
            certificates.clone(),
        ),
        None => axum::Router::new(),
    }
}

/// `main` compiled once with this platform version, in the background: the
/// first start after an update records what no longer compiles.
pub(crate) fn spawn_check(catalog: Arc<DoltSnapshots>, pool: &PgPool) {
    let store = ReleaseStore::new(pool.clone());
    tokio::spawn(async move {
        match flow::check_main(catalog.as_ref(), &store, domain::VERSION).await {
            Ok(true) => tracing::info!(version = domain::VERSION, "configuration: main checked"),
            Ok(false) => {}
            Err(e) => tracing::warn!("configuration: main's compile check: {e:?}"),
        }
    });
}
