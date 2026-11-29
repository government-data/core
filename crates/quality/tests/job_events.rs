//! A job's state from the orchestrator's events (decision 0090, ruling 99)
//! on an ephemeral PostgreSQL: running at its chain's first run, done or
//! failed at its chain's end (the last wins), an operator's job untouched,
//! and the core's cursor that never goes back. Synthetic ids only.

use contracts::ModuleRegistry;
use infrastructure::module_migrations::PgModuleMigrator;
use quality::job_events::{apply, confirm, cursor, parse, CHAIN_FINISHED, RUN_STARTED, VERSION};
use quality::module::QualityModule;
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;

async fn app() -> (testkit::TestDb, sqlx::PgPool) {
    let db = testkit::spawn_test_db().await;
    sqlx::query("CREATE ROLE qd_queue LOGIN PASSWORD 'queue'")
        .execute(&db.pool)
        .await
        .unwrap();
    let mut migrator = PgModuleMigrator::load(&db.pool).await.unwrap();
    ModuleRegistry::new()
        .register(QualityModule::default())
        .run_migrations(&mut migrator)
        .unwrap();
    migrator.run(&db.pool).await.unwrap();
    let options = testkit::app_role(&db).await;
    for sql in [
        "GRANT USAGE ON SCHEMA quality TO app",
        "ALTER TABLE quality.jobs OWNER TO app",
        "ALTER TABLE quality.chain_starts OWNER TO app",
        "ALTER TABLE quality.event_cursors OWNER TO app",
    ] {
        sqlx::query(sql).execute(&db.pool).await.unwrap();
    }
    let app = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await
        .unwrap();
    (db, app)
}

async fn job(app: &sqlx::PgPool, kind: &str, dataset: Option<&str>) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO quality.jobs (kind, dataset, parameters) VALUES ($1, $2, '{}') RETURNING id",
    )
    .bind(kind)
    .bind(dataset)
    .fetch_one(app)
    .await
    .unwrap()
}

async fn state(app: &sqlx::PgPool, id: Uuid) -> (String, Option<String>) {
    sqlx::query_as("SELECT state, error FROM quality.jobs WHERE id = $1")
        .bind(id)
        .fetch_one(app)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_jobs_chain_moves_it_to_running_then_its_last_end() {
    let (_db, app) = app().await;
    let records = job(&app, "records", None).await;
    let evaluate = job(&app, "evaluate", Some("loans")).await;
    for (id, chain) in [(records, "chain-1"), (evaluate, "chain-2")] {
        sqlx::query("INSERT INTO quality.chain_starts (job, chain_id) VALUES ($1, $2)")
            .bind(id)
            .bind(chain)
            .execute(&app)
            .await
            .unwrap();
    }
    let started = |chain: &str| parse(RUN_STARTED, &json!({ "run_id": "r", "chain_id": chain }));
    let finished = |id: Uuid, s: &str| {
        parse(
            CHAIN_FINISHED,
            &json!({ "chain_id": "c", "state": s, "origin": format!("core-job:{id}") }),
        )
    };
    assert!(apply(&app, &started("chain-1").unwrap()).await.unwrap());
    assert_eq!(state(&app, records).await, ("running".into(), None));
    assert!(
        !apply(&app, &started("chain-1").unwrap()).await.unwrap(),
        "twice"
    );
    assert!(!apply(&app, &started("chain-2").unwrap()).await.unwrap());
    assert_eq!(
        state(&app, evaluate).await.0,
        "queued",
        "the operator's own"
    );

    apply(&app, &finished(records, "failed").unwrap())
        .await
        .unwrap();
    assert_eq!(
        state(&app, records).await,
        ("failed".into(), Some("engine".into()))
    );
    // A later start of a repeated run does not reopen it.
    assert!(!apply(&app, &started("chain-1").unwrap()).await.unwrap());
    apply(&app, &finished(records, "succeeded").unwrap())
        .await
        .unwrap();
    assert_eq!(
        state(&app, records).await,
        ("done".into(), None),
        "the last wins"
    );
    assert!(!apply(&app, &finished(evaluate, "succeeded").unwrap())
        .await
        .unwrap());

    assert_eq!(cursor(&app, RUN_STARTED, VERSION).await.unwrap(), 0);
    confirm(&app, RUN_STARTED, VERSION, 7).await.unwrap();
    confirm(&app, RUN_STARTED, VERSION, 3).await.unwrap();
    assert_eq!(
        cursor(&app, RUN_STARTED, VERSION).await.unwrap(),
        7,
        "never back"
    );
    assert_eq!(cursor(&app, CHAIN_FINISHED, VERSION).await.unwrap(), 0);
}
