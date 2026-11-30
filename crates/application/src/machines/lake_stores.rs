//! A module's stores on the main lake (quality-sdk decision 0019 point 4):
//! a bucket of its own, `qd-store-<module>-<name>`, outside the
//! warehouses, and one user limited to it with the keys the module's agent
//! issued. Asked of the main lake's adapter; asking again changes nothing.
//! Each store is audited (`lake:store` on `lake/<lake key>/store/<bucket>`),
//! never with its keys; no key is logged.

use auth_gateway::{Lake, Machine};

use crate::lake::{LakeError, LakeKeys, WarehouseMade};

use super::audit::{self, Origin};
use super::MachinesService;

/// Every store's bucket starts so (never a warehouse's `qd-tenant-`).
use contracts::lake_admin::STORE_BUCKET_PREFIX;

/// The most stores one call takes (the manifest's limit).
pub const MAX_STORES: usize = 4;

/// The bucket of `module`'s store `name`.
pub fn store_bucket(module: &str, name: &str) -> String {
    format!("{STORE_BUCKET_PREFIX}{module}-{name}")
}

/// Whether `name` is a store's name as the manifest takes it: 1 to 32 of
/// `[a-z0-9-]`, and its bucket with `module` at most 63 bytes, not ending
/// in `-` and without `--`.
pub fn valid_store(module: &str, name: &str) -> bool {
    let plain = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    let bucket = store_bucket(module, name);
    (1..=32).contains(&name.len())
        && plain(name)
        && plain(module)
        && !module.is_empty()
        && bucket.len() <= 63
        && !bucket.ends_with('-')
        && !bucket.contains("--")
}

/// What became of one store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreState {
    Made,
    Present,
    /// Not made: the lake's words, never a key.
    Failed(String),
}

/// One store's outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreOutcome {
    pub name: String,
    pub bucket: String,
    pub state: StoreState,
}

impl MachinesService {
    /// Makes each of `module`'s `stores` (name and keys) on the main lake,
    /// with its user, for the agent `caller`; one that fails is reported,
    /// the others still made. No adapter: [`LakeError::Unavailable`].
    pub async fn ensure_lake_stores(
        &self,
        module: &str,
        stores: &[(String, LakeKeys)],
        caller: &Machine,
        origin: &Origin,
    ) -> Result<Vec<StoreOutcome>, LakeError> {
        if stores.len() > MAX_STORES {
            return Err(LakeError::Invalid(format!("at most {MAX_STORES} stores")));
        }
        if let Some((name, _)) = stores.iter().find(|(n, _)| !valid_store(module, n)) {
            return Err(LakeError::Invalid(format!(
                "{name:?} is not a store's name"
            )));
        }
        let Some(api) = &self.lake_api else {
            return Err(LakeError::Unavailable("no lake adapter".into()));
        };
        let lake = Lake::main();
        let admin = api.for_lake(&lake, "");
        let mut outcomes = Vec::with_capacity(stores.len());
        for (name, keys) in stores {
            let bucket = store_bucket(module, name);
            let state = match admin.ensure_store(&bucket).await {
                Ok(WarehouseMade::Failed { step, detail }) => {
                    StoreState::Failed(format!("{step}: {detail}"))
                }
                Ok(made) => match admin.ensure_store_user(&bucket, keys).await {
                    Ok(()) if made == WarehouseMade::Made => StoreState::Made,
                    Ok(()) => StoreState::Present,
                    Err(e) => StoreState::Failed(e.to_string()),
                },
                Err(e) => StoreState::Failed(e.to_string()),
            };
            if state != StoreState::Present {
                let event =
                    audit::lake_store(&lake, &bucket, &state, caller, origin, self.clock.now());
                if let Err(e) = self.record(event).await {
                    tracing::warn!(%bucket, error = %e, "the store's audit");
                }
            }
            outcomes.push(StoreOutcome {
                name: name.clone(),
                bucket,
                state,
            });
        }
        Ok(outcomes)
    }
}
