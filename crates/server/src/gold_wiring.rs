//! Gold installed by the core (decision 0090, ruling of 2026-12-01 on gap
//! B): at start, then every minute, the module that provides `sql-query`
//! (the query engine, never named here) and its version, as the update
//! agent last told them, with the compiler's version, name the install
//! that is due; `quality::gold_install` queues it once, and the chains'
//! hand-over gives it to the orchestrator. Only where the core hands jobs
//! to an orchestrator (`ORCHESTRATOR_INTERNAL_URL`).

use std::time::Duration;

use application::updates::InstalledModule;
use infrastructure::{PgMaintenanceStore, PgPool};

/// The capability of the engine gold lives in.
const QUERY_ENGINE: &str = "sql-query";

/// How often the installed modules are looked at again.
const EVERY: Duration = Duration::from_secs(60);

/// The query engine's module and version among `modules`, if one is
/// installed.
fn query_engine(modules: &[InstalledModule]) -> Option<(&str, &str)> {
    modules
        .iter()
        .find(|m| {
            m.capabilities.iter().any(|c| c.name == QUERY_ENGINE)
                || m.provides.iter().any(|p| p == QUERY_ENGINE)
        })
        .map(|m| (m.name.as_str(), m.version.as_str()))
}

/// The install due now, if a query engine is installed.
async fn due(store: &PgMaintenanceStore) -> Result<Option<String>, String> {
    let Some(json) = store.modules().await? else {
        return Ok(None);
    };
    let modules: Vec<InstalledModule> =
        serde_json::from_value(json).map_err(|e| format!("installed modules: {e}"))?;
    Ok(query_engine(&modules).map(|(name, version)| {
        quality::gold_install::version(name, version, quality_jobs::COMPILER_VERSION)
    }))
}

pub(crate) fn spawn(pool: &PgPool) {
    let orchestrated = std::env::var("ORCHESTRATOR_INTERNAL_URL")
        .ok()
        .is_some_and(|v| !v.trim().is_empty());
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    if !orchestrated {
        return;
    }
    let pool = pool.clone();
    rt.spawn(async move {
        let store = PgMaintenanceStore::new(pool.clone());
        loop {
            match due(&store).await {
                Ok(Some(version)) => {
                    match quality::gold_install::queue_if_due(&pool, &version).await {
                        Ok(Some(job)) => tracing::info!(%job, version, "gold's install queued"),
                        Ok(None) => {}
                        Err(e) => tracing::warn!("queueing gold's install: {e}"),
                    }
                }
                Ok(None) => {}
                Err(e) => tracing::warn!("gold's install: {e}"),
            }
            tokio::time::sleep(EVERY).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(name: &str, version: &str, extra: serde_json::Value) -> InstalledModule {
        let mut m = serde_json::json!({ "name": name, "version": version });
        if let (Some(o), Some(e)) = (m.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        serde_json::from_value(m).unwrap()
    }

    #[test]
    fn the_query_engine_is_whoever_provides_sql_query() {
        let lake = module(
            "lake-rustfs",
            "1.0.0",
            serde_json::json!({ "provides": ["lake"] }),
        );
        let engine = module(
            "engine-trino",
            "0.1.4",
            serde_json::json!({ "capabilities": [{ "name": "sql-query", "version": 1 }] }),
        );
        assert_eq!(query_engine(std::slice::from_ref(&lake)), None);
        assert_eq!(
            query_engine(&[lake, engine]),
            Some(("engine-trino", "0.1.4"))
        );
    }
}
