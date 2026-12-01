//! The quality jobs' state from the orchestrator's events (decision 0090,
//! ruling 99): every two seconds, the events of `orchestrator.run.started`
//! and `orchestrator.chain.finished` (v1) stored since the core's cursor
//! are applied in order to the jobs a person asked for, and the cursor
//! moves past them. Each replica may run it: applying an event twice
//! changes nothing, and the cursor never goes back. Before the first
//! round, the opened cuts whose chain already ended are settled failed.

use std::time::Duration;

use application::events::EventsStore;
use infrastructure::module_events_repo::PgModuleEvents;
use infrastructure::PgPool;
use quality::job_events::{
    apply, confirm, cursor, parse, settle_ended, CHAIN_FINISHED, RUN_STARTED, VERSION,
};

/// The most events read of a topic in one round.
const BATCH: usize = 200;

/// One round over both topics; how many jobs changed.
async fn round(pool: &PgPool, store: &PgModuleEvents) -> Result<u64, String> {
    let mut changed = 0;
    for topic in [RUN_STARTED, CHAIN_FINISHED] {
        let after = cursor(pool, topic, VERSION)
            .await
            .map_err(|e| e.to_string())?;
        let events = store.after(topic, VERSION, after, BATCH).await?;
        let Some(last) = events.last().map(|e| e.seq) else {
            continue;
        };
        for e in &events {
            if let Some(event) = parse(&e.topic, &e.data) {
                if apply(pool, &event).await.map_err(|e| e.to_string())? {
                    changed += 1;
                }
            }
        }
        confirm(pool, topic, VERSION, last)
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(changed)
}

/// Starts the loop, when a runtime is there.
pub(crate) fn spawn(pool: PgPool) {
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let store = PgModuleEvents::new(pool.clone());
    rt.spawn(async move {
        match settle_ended(&pool).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(cuts = n, "opened cuts whose chain had ended settled failed"),
            Err(e) => tracing::warn!("settling the opened cuts whose chain ended: {e}"),
        }
        loop {
            match round(&pool, &store).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(jobs = n, "jobs' state from the orchestrator's events"),
                Err(e) => tracing::warn!("the orchestrator's events: {e}"),
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}
