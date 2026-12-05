//! The lake over its standard protocols (decision 0078, step 8), for the
//! modules' `/v1/lake` routes (decision 0107): each grant's session policy
//! asked of the main lake's adapter and cached; the issuer and the adapter
//! found on the main lake's approved machine. `None` until the
//! installation has an STS issuer and a lake admin adapter.

use std::sync::Arc;

use application::lake::Lake;
use infrastructure::lake_admins::AdapterLakeAdmins;
use infrastructure::lake_policies::SessionPolicies;
use infrastructure::standard_lake::StandardLake;
use infrastructure::{PgLakeRootKeys, PgPool, SecretBox};

/// The lake, or `None` without its issuer or its admin adapter.
pub(crate) fn standard_lake(
    pool: &PgPool,
    sealer: &SecretBox,
) -> Result<Option<Arc<dyn Lake>>, Box<dyn std::error::Error>> {
    let Some(issuer) = infrastructure::rustfs_sts::issuer_from_env()? else {
        return Ok(None);
    };
    let keys = Arc::new(PgLakeRootKeys::new(pool.clone(), sealer.clone()));
    let registry = Arc::new(infrastructure::PgMachines::new(pool.clone()));
    let issuer = issuer.finding_main_lake_in(registry.clone());
    let admins = match AdapterLakeAdmins::from_env(keys) {
        Ok(admins) => Arc::new(admins.finding_main_lake_in(registry)),
        Err(e) => {
            tracing::warn!(error = %e, "no lake admin adapter: the modules reach no lake");
            return Ok(None);
        }
    };
    let policies = Arc::new(SessionPolicies::new(admins.clone(), admins));
    Ok(Some(Arc::new(StandardLake::new(issuer, policies))))
}
