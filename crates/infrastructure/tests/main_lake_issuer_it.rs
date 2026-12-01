//! The jobs' STS issuer finds the main lake in the machines on Postgres
//! (decision 0091, point 4, as amended): no lake before one is approved,
//! its gate once it is, with no restart; an endpoint set still wins.
//! Needs Docker.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use auth_gateway::{MachineRegistry, MachineRole};
use infrastructure::lake_issuer::MainLakeIssuer;
use infrastructure::PgMachines;
use sqlx::postgres::PgPoolOptions;

fn t0() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

fn issuer() -> MainLakeIssuer {
    MainLakeIssuer::new(
        reqwest::Client::new(),
        infrastructure::rustfs_sts::properties,
        "ak",
        "sk",
    )
}

#[tokio::test]
async fn the_issuer_follows_the_approved_lake_machine() {
    let db = testkit::spawn_test_db().await;
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(testkit::app_role(&db).await)
        .await
        .unwrap();
    let registry = Arc::new(PgMachines::new(pool));
    let found = issuer().finding_main_lake_in(registry.clone());
    let set = issuer()
        .at(Some("https://lake.example".into()))
        .finding_main_lake_in(registry.clone());

    assert_eq!(found.endpoint().await, Ok(None));
    let app = registry.create_approved("app-1", MachineRole::App, t0());
    app.await.unwrap().unwrap();
    assert_eq!(found.endpoint().await, Ok(None));

    let lake = registry.create_approved("lake-1", MachineRole::Lake, t0());
    lake.await.unwrap().unwrap();
    let now = found.endpoint().await.unwrap();
    assert_eq!(now.as_deref(), Some("https://lake-1"));
    let wins = set.endpoint().await.unwrap();
    assert_eq!(wins.as_deref(), Some("https://lake.example"));
}
