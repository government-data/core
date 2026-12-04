//! The quality module's migrations on PostgreSQL, through the module seam:
//! applied once after infrastructure's, idempotent, refused if changed.

use contracts::{Migration, Module, ModuleRegistry};
use infrastructure::module_migrations::{ModuleMigrationError, PgModuleMigrator};
use quality::module::QualityModule;

async fn migrate(registry: &ModuleRegistry, pool: &infrastructure::PgPool) -> Vec<String> {
    let mut migrator = PgModuleMigrator::load(pool).await.unwrap();
    registry.run_migrations(&mut migrator).unwrap();
    migrator.run(pool).await.unwrap()
}

#[tokio::test]
async fn the_module_schema_is_created_once() {
    let db = testkit::spawn_test_db().await;
    // The installer creates the queue's role before the migrations grant it.
    sqlx::query("CREATE ROLE qd_queue LOGIN")
        .execute(&db.pool)
        .await
        .unwrap();
    let registry = ModuleRegistry::new().register(QualityModule::default());
    assert_eq!(
        migrate(&registry, &db.pool).await,
        [
            "quality::0001_jobs",
            "quality::0002_queue",
            "quality::0003_results",
            "quality::0004_schedules",
            "quality::0005_manifests",
            "quality::0006_sources",
            "quality::0007_source_tables",
            "quality::0008_rule_tests",
            "quality::0009_lake_tables",
            "quality::0010_source_records",
            "quality::0011_schedule_triggers",
            "quality::0012_console",
            "quality::0013_rule_results_grouping",
            "quality::0014_field_quality",
            "quality::0015_entity_keys",
            "quality::0016_icd",
            "quality::0017_recency",
            "quality::0018_group_metrics",
            "quality::0019_distribution_checks",
            "quality::0020_job_stats",
            "quality::0021_cells",
            "quality::0022_queue_findings",
            "quality::0023_remediation_slas",
            "quality::0024_queue_machines",
            "quality::0025_trino_hold",
            "quality::0026_jobs_uses_trino",
            "quality::0027_claim_in_maintenance",
            "quality::0028_claim_without_trino_hold",
            "quality::0029_gold_run_seq",
            "quality::0030_job_bundles",
            "quality::0031_field_quality_floating",
            "quality::0032_job_reports",
            "quality::0033_job_bundles_source",
            "quality::0034_schedule_fires",
            "quality::0035_chain_starts",
            "quality::0036_entity_lookups",
            "quality::0037_event_cursors",
            "quality::0040_catalog_jobs",
            "quality::0041_gold_install",
            "quality::0042_cut_failed_step",
            "quality::0043_configuration_releases",
            "quality::0044_advisor_links",
            "quality::0045_tenants_contract",
            "quality::0046_campaigns",
            "quality::0047_slas_jobs",
            "quality::0048_campaigns_marked_rules",
            "quality::0049_campaigns_name_en",
            "quality::0050_declared_sources",
            "quality::0051_release_campaigns_schedules"
        ]
    );
    assert_eq!(migrate(&registry, &db.pool).await, Vec::<String>::new());

    // One organisation (decisions 0076 and 0101): no row-level security but
    // the queue's own on its jobs (decision 0066), not forced on the owner.
    let secured: Vec<(String, bool)> = sqlx::query_as(
        "SELECT oid::regclass::text, relforcerowsecurity FROM pg_class \
          WHERE relnamespace = 'quality'::regnamespace AND relrowsecurity",
    )
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert_eq!(secured, [("quality.jobs".to_string(), false)]);
    sqlx::query("INSERT INTO quality.jobs (kind, dataset) VALUES ('evaluate', 'clientes')")
        .execute(&db.pool)
        .await
        .unwrap();
}

/// A module whose first migration changed after it was applied.
struct Edited(&'static str);

impl Module for Edited {
    fn name(&self) -> &'static str {
        "edited"
    }
    fn migrations(&self) -> Vec<Migration> {
        vec![Migration::new("0001_a", self.0)]
    }
}

#[tokio::test]
async fn a_migration_changed_after_it_was_applied_is_refused() {
    let db = testkit::spawn_test_db().await;
    migrate(
        &ModuleRegistry::new().register(Edited("CREATE TABLE a (b int);")),
        &db.pool,
    )
    .await;
    let migrator = PgModuleMigrator::load(&db.pool).await.unwrap();
    let changed = migrator.verify([("edited::0001_a".to_string(), "CREATE TABLE a (b bigint);")]);
    assert!(matches!(changed, Err(ModuleMigrationError::Changed { id }) if id == "edited::0001_a"));
    assert!(migrator
        .verify([("edited::0001_a".to_string(), "CREATE TABLE a (b int);")])
        .is_ok());
}

/// Two processes starting together (bootstrap-admin and serve, or two
/// replicas) apply each migration once.
#[tokio::test]
async fn two_processes_migrating_together_apply_each_migration_once() {
    let db = testkit::spawn_test_db().await;
    sqlx::query("CREATE ROLE qd_queue LOGIN")
        .execute(&db.pool)
        .await
        .unwrap();
    let run = || async {
        let mut migrator = PgModuleMigrator::load(&db.pool).await.unwrap();
        ModuleRegistry::new()
            .register(QualityModule::default())
            .run_migrations(&mut migrator)
            .unwrap();
        migrator.run(&db.pool).await.unwrap()
    };
    let (a, b) = tokio::join!(run(), run());
    let mut applied: Vec<String> = a.into_iter().chain(b).collect();
    applied.sort();
    assert_eq!(
        applied,
        [
            "quality::0001_jobs",
            "quality::0002_queue",
            "quality::0003_results",
            "quality::0004_schedules",
            "quality::0005_manifests",
            "quality::0006_sources",
            "quality::0007_source_tables",
            "quality::0008_rule_tests",
            "quality::0009_lake_tables",
            "quality::0010_source_records",
            "quality::0011_schedule_triggers",
            "quality::0012_console",
            "quality::0013_rule_results_grouping",
            "quality::0014_field_quality",
            "quality::0015_entity_keys",
            "quality::0016_icd",
            "quality::0017_recency",
            "quality::0018_group_metrics",
            "quality::0019_distribution_checks",
            "quality::0020_job_stats",
            "quality::0021_cells",
            "quality::0022_queue_findings",
            "quality::0023_remediation_slas",
            "quality::0024_queue_machines",
            "quality::0025_trino_hold",
            "quality::0026_jobs_uses_trino",
            "quality::0027_claim_in_maintenance",
            "quality::0028_claim_without_trino_hold",
            "quality::0029_gold_run_seq",
            "quality::0030_job_bundles",
            "quality::0031_field_quality_floating",
            "quality::0032_job_reports",
            "quality::0033_job_bundles_source",
            "quality::0034_schedule_fires",
            "quality::0035_chain_starts",
            "quality::0036_entity_lookups",
            "quality::0037_event_cursors",
            "quality::0040_catalog_jobs",
            "quality::0041_gold_install",
            "quality::0042_cut_failed_step",
            "quality::0043_configuration_releases",
            "quality::0044_advisor_links",
            "quality::0045_tenants_contract",
            "quality::0046_campaigns",
            "quality::0047_slas_jobs",
            "quality::0048_campaigns_marked_rules",
            "quality::0049_campaigns_name_en",
            "quality::0050_declared_sources",
            "quality::0051_release_campaigns_schedules"
        ]
    );
}
