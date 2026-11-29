//! The cuts a person opens, handed to the orchestrator as their chains
//! (decision 0090, ruling 120): _Run now_ and a map's first cut open a cut
//! with no schedule; its chain is prepare, extract and evaluate, as a
//! schedule's fire answers it, started once. A schedule's cut is the
//! orchestrator's own fire and is not handed over.

use std::sync::Mutex;

use chrono::{TimeZone, Utc};
use contracts::ModuleRegistry;
use infrastructure::module_migrations::PgModuleMigrator;
use quality::catalog::{Catalog, CatalogSnapshot, DatasetMapping};
use quality::chain_starts::{hand_over, Chains};
use quality::firing::{open_cut, CutRequest};
use quality::module::QualityModule;
use quality::schedule::Rerun;
use quality::schedules_api::Step;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use uuid::Uuid;

/// Has `loans`, read from a source.
struct Loans;
#[async_trait::async_trait]
impl Catalog for Loans {
    async fn snapshot(&self, dataset: &str) -> Result<Option<CatalogSnapshot>, String> {
        if dataset != "loans" {
            return Ok(None);
        }
        Ok(Some(CatalogSnapshot {
            commit: "c1".into(),
            mapping: "dataset: loans\nsource: loans\nfrom: { source: core, table: public.loans }\nkey: [Id]\nfields:\n  Id: { column: loan_id, type: text }\n".into(),
            others: Vec::new(),
            rules: Vec::new(),
        }))
    }
    async fn mappings(&self) -> Result<Vec<DatasetMapping>, String> {
        Ok(Vec::new())
    }
}

/// What the orchestrator was asked to start: each job and its steps.
#[derive(Default)]
struct Started(Mutex<Vec<(Uuid, Vec<Value>)>>);
#[async_trait::async_trait]
impl Chains for Started {
    async fn start(&self, job: Uuid, steps: &[Step]) -> Result<String, String> {
        let steps = steps
            .iter()
            .map(|s| serde_json::to_value(s).unwrap())
            .collect();
        self.0.lock().unwrap().push((job, steps));
        Ok(format!("chain-{job}"))
    }
}

async fn app() -> (testkit::TestDb, PgPool) {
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
        "ALTER TABLE quality.schedules OWNER TO app",
        "ALTER TABLE quality.cuts OWNER TO app",
        "ALTER TABLE quality.chain_starts OWNER TO app",
    ] {
        sqlx::query(sql).execute(&db.pool).await.unwrap();
    }
    let app = PgPoolOptions::new()
        .max_connections(4)
        .connect_with(options)
        .await
        .unwrap();
    (db, app)
}

/// Opens `dataset`'s cut of 16 October 2026, by `schedule` or by a person.
async fn open(app: &PgPool, dataset: &str, schedule: Option<Uuid>) -> Uuid {
    let request = CutRequest {
        dataset,
        date: Utc
            .with_ymd_and_hms(2026, 10, 16, 0, 0, 0)
            .unwrap()
            .date_naive(),
        rerun: Rerun::Block,
        schedule,
        requested_by: None,
        due_at: Utc::now(),
    };
    let mut tx = app.begin().await.unwrap();
    let (_, _, job) = open_cut(&mut tx, &request).await.unwrap();
    tx.commit().await.unwrap();
    job.unwrap()
}

#[tokio::test]
async fn a_cut_a_person_opened_starts_its_chain_once_and_a_schedules_does_not() {
    let (_db, app) = app().await;
    let schedule: Uuid = sqlx::query_scalar(
        "INSERT INTO quality.schedules (cron, fires, dataset, rerun, next_fire_at)
         VALUES ('0 6 * * *', 'cut', 'cards', 'block', now()) RETURNING id",
    )
    .fetch_one(&app)
    .await
    .unwrap();
    let by_hand = open(&app, "loans", None).await;
    open(&app, "cards", Some(schedule)).await;

    let chains = Started::default();
    assert_eq!(
        hand_over(&app, &chains, None).await.unwrap(),
        0,
        "no catalog"
    );
    assert_eq!(hand_over(&app, &chains, Some(&Loans)).await.unwrap(), 1);
    assert_eq!(
        hand_over(&app, &chains, Some(&Loans)).await.unwrap(),
        0,
        "once"
    );

    let started = chains.0.lock().unwrap();
    let (job, steps) = &started[0];
    assert_eq!(*job, by_hand);
    let kinds: Vec<&str> = steps.iter().map(|s| s["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["prepare", "extract", "evaluate"]);
    assert_eq!(
        steps[1]["parameters"],
        json!({ "dataset": "loans", "cut": "2026-10-16", "job": by_hand })
    );
    assert_eq!(steps[0]["setup"]["key"], "dataset:loans");
}
