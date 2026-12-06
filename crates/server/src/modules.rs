//! The in-process feature modules this server mounts (`contracts::Module`),
//! and their migrations on PostgreSQL. None since data quality left for its
//! own module (decision 0107); the seam stays for whatever the core mounts
//! in process. `bootstrap-admin` applies them after `infrastructure`'s (it
//! creates their bookkeeping table); `serve` applies them again, which does
//! nothing when they are in place, and refuses to start if one already
//! applied has changed.

use contracts::{MigrationReport, ModuleRegistry};
use infrastructure::module_migrations::PgModuleMigrator;
use infrastructure::PgPool;

/// The modules as their schema: what `migrate` and `init` need.
pub(crate) fn registry() -> ModuleRegistry {
    ModuleRegistry::new()
}

pub(crate) async fn migrate(
    modules: &ModuleRegistry,
    pool: &PgPool,
) -> Result<MigrationReport, Box<dyn std::error::Error>> {
    let mut migrator = PgModuleMigrator::load(pool).await?;
    migrator.verify(modules.modules().iter().flat_map(|m| {
        m.migrations()
            .into_iter()
            .map(move |mig| (format!("{}::{}", m.name(), mig.name), mig.sql))
    }))?;
    let report = modules.run_migrations(&mut migrator)?;
    migrator.run(pool).await?;
    Ok(report)
}
