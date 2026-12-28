//! The lake over its standard protocols (decision 0078, step 8), for the
//! modules' `/v1/lake` routes (decision 0107): each grant's session policy
//! asked of the main lake's adapter and cached; the issuer and the adapter
//! found on the main lake's approved machine. `None` until the
//! installation has an STS issuer and a lake admin adapter.

use std::sync::Arc;

use application::lake::{Lake, LakeAdmins};
use infrastructure::lake_admins::AdapterLakeAdmins;
use infrastructure::lake_policies::SessionPolicies;
use infrastructure::standard_lake::StandardLake;
use infrastructure::{PgLakeRootKeys, PgPool, SecretBox};

/// The lake and the main lake's admin adapter.
pub(crate) type LakeAndAdmin = (Arc<dyn Lake>, Arc<dyn LakeAdmins>);

/// The lake and the main lake's admin adapter (the admin also for a files
/// source's events, quality decision 0114, amendment of 2026-12-24), or
/// `None` without its issuer or its admin adapter.
pub(crate) fn standard_lake_and_admin(
    pool: &PgPool,
    sealer: &SecretBox,
) -> Result<Option<LakeAndAdmin>, Box<dyn std::error::Error>> {
    let Some(issuer) = infrastructure::rustfs_sts::issuer_from_env()? else {
        return Ok(None);
    };
    let keys = Arc::new(PgLakeRootKeys::new(pool.clone(), sealer.clone()));
    let registry = Arc::new(infrastructure::PgMachines::new(pool.clone()));
    // A lake on DRBD (core decision 0109) is reached by its stable name,
    // whichever machine holds it.
    let drbd: Arc<dyn auth_gateway::LakeDrbdStore> =
        Arc::new(infrastructure::PgLakeDrbd::new(pool.clone()));
    let issuer = issuer
        .finding_main_lake_in(registry.clone())
        .following_drbd(drbd.clone());
    let admins = match AdapterLakeAdmins::from_env(keys) {
        Ok(admins) => Arc::new(admins.finding_main_lake_in(registry).following_drbd(drbd)),
        Err(e) => {
            tracing::warn!(error = %e, "no lake admin adapter: the modules reach no lake");
            return Ok(None);
        }
    };
    let policies = Arc::new(SessionPolicies::new(admins.clone(), admins.clone()));
    let lake: Arc<dyn Lake> = Arc::new(StandardLake::new(issuer, policies));
    Ok(Some((lake, admins as Arc<dyn LakeAdmins>)))
}
