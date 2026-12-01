//! Gold's install (decision 0090, ruling of 2026-12-01 on gap B): queued
//! once per engine and compiler version until one ends done; the findings
//! key generated once, kept sealed, the same at every ask.

use contracts::ModuleRegistry;
use infrastructure::module_migrations::PgModuleMigrator;
use quality::gold_install::{findings_key, queue_if_due};
use quality::module::QualityModule;
use quality::source_store::Sealer;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;

/// Seals by reversing, so a sealed key is never the key.
struct Reversed;
impl Sealer for Reversed {
    fn seal(&self, plain: &str) -> Result<String, String> {
        Ok(format!(
            "sealed:{}",
            plain.chars().rev().collect::<String>()
        ))
    }
    fn open(&self, sealed: &str) -> Result<String, String> {
        let s = sealed.strip_prefix("sealed:").ok_or("not sealed")?;
        Ok(s.chars().rev().collect())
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
        "ALTER TABLE quality.findings_keys OWNER TO app",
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

#[tokio::test]
async fn an_install_is_queued_once_per_version_until_one_is_done() {
    let (_db, app) = app().await;
    let v1 = "engine-trino@0.1.4/quality-jobs 0.1.0";
    let job = queue_if_due(&app, v1).await.unwrap().unwrap();
    assert_eq!(queue_if_due(&app, v1).await.unwrap(), None, "queued");
    sqlx::query("UPDATE quality.jobs SET state = 'failed' WHERE id = $1")
        .bind(job)
        .execute(&app)
        .await
        .unwrap();
    let again = queue_if_due(&app, v1).await.unwrap().unwrap();
    sqlx::query("UPDATE quality.jobs SET state = 'done' WHERE id = $1")
        .bind(again)
        .execute(&app)
        .await
        .unwrap();
    assert_eq!(queue_if_due(&app, v1).await.unwrap(), None, "installed");
    let v2 = "engine-trino@0.1.5/quality-jobs 0.1.0";
    assert!(queue_if_due(&app, v2).await.unwrap().is_some(), "updated");
    let (kind, dataset): (String, Option<String>) =
        sqlx::query_as("SELECT kind, dataset FROM quality.jobs WHERE id = $1")
            .bind(job)
            .fetch_one(&app)
            .await
            .unwrap();
    assert_eq!((kind.as_str(), dataset), ("install", None));
}

#[tokio::test]
async fn the_findings_key_is_made_once_and_kept_sealed() {
    let (_db, app) = app().await;
    let key = findings_key(&app, &Reversed).await.unwrap();
    assert_eq!(key.len(), 64);
    assert_eq!(findings_key(&app, &Reversed).await.unwrap(), key);
    let sealed: String = sqlx::query_scalar("SELECT sealed FROM quality.findings_keys")
        .fetch_one(&app)
        .await
        .unwrap();
    assert!(!sealed.contains(&key));
}
