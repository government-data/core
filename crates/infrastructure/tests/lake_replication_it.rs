//! What the replication left of the warehouse, on Postgres
//! (`lake_replication`, 0066 step 11), connected as the application's role.
//! Needs Docker.

use std::time::{Duration, SystemTime};

use auth_gateway::{Lake, ReplicationOutcome, ReplicationStateStore, ReplicationStep};
use infrastructure::PgReplicationState;
use sqlx::postgres::PgPoolOptions;

const W: &str = "qd-lake";

fn at(secs: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + secs)
}

#[tokio::test]
async fn the_warehouse_keeps_its_last_outcome_and_when_it_was_first_configured() {
    let db = testkit::spawn_test_db().await;
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect_with(testkit::app_role(&db).await)
        .await
        .unwrap();
    let store = PgReplicationState::new(pool);
    let failed = ReplicationOutcome::Failed {
        step: ReplicationStep::Rule,
        detail: "HTTP 403 AccessDenied".into(),
    };
    async {
        assert!(store.all().await.unwrap().is_empty());
        let keys = ReplicationOutcome::NoKeys { lake: Lake::main() };
        let first = store.record(W, &keys, at(0)).await.unwrap();
        assert_eq!(first.configured_at, None);
        let configured = store
            .record(W, &ReplicationOutcome::Configured, at(1))
            .await;
        assert_eq!(configured.unwrap().configured_at, Some(at(1)));
        let later = store.record(W, &failed, at(60)).await.unwrap();
        assert_eq!(
            (later.configured_at, later.checked_at),
            (Some(at(1)), at(60))
        );
        let all = store.all().await.unwrap();
        let read: Vec<_> = all
            .iter()
            .map(|s| (s.warehouse.as_str(), s.outcome.clone()))
            .collect();
        assert_eq!(read, [(W, failed.clone())]);
        // Only the warehouse's name is stored (decision 0101).
        let other = store.record("qd-other", &keys, at(61)).await;
        assert!(other.is_err(), "{other:?}");
    }
    .await;
}
