//! Each lake's adapter, as the core reaches it (decision 0078, step 11, the
//! user's rulings of 2026-11-24): `application::lake::LakeAdmins` over the
//! generic client of `lake-admin/1`. The main lake's adapter is at
//! `LAKE_ADMIN_URL` (until the module's manifest declares it, step 17);
//! with that empty, at `admin.<machine>` on port 443 of the main lake's
//! approved machine, found in the registry at each call, so a lake approved
//! after the API started is reached without a restart (decision 0091,
//! point 4, as amended 2026-12-01). A replica's is at `admin.<machine>` on
//! port 443 too, the name its gate passes through to it (decision 0091,
//! ruling 72), its certificate of role `lake-replica`. Every call presents the application VM's certificate
//! (`LAKE_ADMIN_CERT_FILE`, by default `LAKE_CLIENT_CERT_FILE`) and trusts the installation's CA alone
//! (`LAKE_ADMIN_CA_FILE`, by default `CA_CERT_FILE`), both read again for
//! each lake asked, so a renewed certificate is presented without a
//! restart; a replication carries the replica's root keys, read from the
//! sealed store for that call (decision 0078, amendment of 2026-12-01).

use std::path::PathBuf;
use std::sync::Arc;

use application::lake::{
    LakeAdmin, LakeAdmins, LakeCredentialKind, LakeError, LakeGrant, LakeHealth, LakeKeys,
    ManagedPolicy, MoveInventory, MoveKeys, MoveReplication, MoveSettle, MoveSettled, PoolRef,
    PoolState, PoolsReload, PoolsReloaded, PoolsState, Rebalance, ReplicaTarget, ReplicationState,
    ReplicationSync, RetentionRules, SessionPolicy, WarehouseMade,
};
use async_trait::async_trait;
use auth_gateway::{Lake, LakeRootKeyStore, MachineRegistry};

use crate::lake_admin_client::LakeAdminClient;

/// Where a replica's adapter listens (the user's ruling of 2026-11-24).
pub const REPLICA_ADAPTER_PORT: u16 = 443;

/// The role of a replica's machines, which its adapter's certificate
/// carries.
pub const REPLICA_ROLE: &str = "lake-replica";

/// The CA and the certificate the core presents.
#[derive(Debug, Clone)]
enum Pems {
    Files { ca: PathBuf, identity: PathBuf },
    Given { ca: String, identity: String },
}

impl Pems {
    fn read(&self) -> Result<(String, String), String> {
        match self {
            Self::Files { ca, identity } => {
                let read = |p: &PathBuf| {
                    std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))
                };
                Ok((read(ca)?, read(identity)?))
            }
            Self::Given { ca, identity } => Ok((ca.clone(), identity.clone())),
        }
    }
}

/// The lakes' adapters.
#[derive(Clone)]
pub struct AdapterLakeAdmins {
    main: Option<String>,
    /// Where the main lake's machine is found without `main`.
    registry: Option<Arc<dyn MachineRegistry>>,
    /// The lake's DRBD nodes (core decision 0109): once the main lake
    /// machine runs DRBD its adapter is reached at the lake's stable name,
    /// which follows the machine holding the lake.
    drbd: Option<Arc<dyn auth_gateway::LakeDrbdStore>>,
    moves: Option<Arc<dyn auth_gateway::LakeMoves>>,
    pems: Pems,
    keys: Arc<dyn LakeRootKeyStore>,
    replica_prefix: &'static str,
    replica_port: u16,
}

impl std::fmt::Debug for AdapterLakeAdmins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdapterLakeAdmins")
            .field("main", &self.main)
            .field("registry", &self.registry.is_some())
            .field("replica_prefix", &self.replica_prefix)
            .field("replica_port", &self.replica_port)
            .finish_non_exhaustive()
    }
}

impl AdapterLakeAdmins {
    /// From `LAKE_ADMIN_URL` (optional: without it the main lake's adapter
    /// is not reached), `LAKE_ADMIN_CA_FILE` or `CA_CERT_FILE`, and
    /// `LAKE_ADMIN_CERT_FILE` or `LAKE_CLIENT_CERT_FILE`.
    pub fn from_env(keys: Arc<dyn LakeRootKeyStore>) -> Result<Self, String> {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let ca = var("LAKE_ADMIN_CA_FILE")
            .or_else(|| var("CA_CERT_FILE"))
            .ok_or("neither LAKE_ADMIN_CA_FILE nor CA_CERT_FILE is set")?;
        let identity = var("LAKE_ADMIN_CERT_FILE")
            .or_else(|| var("LAKE_CLIENT_CERT_FILE"))
            .ok_or("neither LAKE_ADMIN_CERT_FILE nor LAKE_CLIENT_CERT_FILE is set")?;
        let pems = Pems::Files {
            ca: ca.into(),
            identity: identity.into(),
        };
        Ok(Self::with(var("LAKE_ADMIN_URL"), pems, keys))
    }

    /// The main lake's adapter at `main`, with the CA and the core's
    /// certificate given whole (tests).
    pub fn new(
        main: Option<&str>,
        ca_pem: &str,
        identity_pem: &str,
        keys: Arc<dyn LakeRootKeyStore>,
    ) -> Self {
        let pems = Pems::Given {
            ca: ca_pem.into(),
            identity: identity_pem.into(),
        };
        Self::with(main.map(str::to_string), pems, keys)
    }

    fn with(main: Option<String>, pems: Pems, keys: Arc<dyn LakeRootKeyStore>) -> Self {
        Self {
            main,
            registry: None,
            drbd: None,
            moves: None,
            pems,
            keys,
            replica_prefix: crate::ca::LAKE_ADMIN_PREFIX,
            replica_port: REPLICA_ADAPTER_PORT,
        }
    }

    /// Without `LAKE_ADMIN_URL`, the main lake's adapter is on its approved
    /// machine in `registry`, as a replica's is on its own.
    pub fn finding_main_lake_in(mut self, registry: Arc<dyn MachineRegistry>) -> Self {
        self.registry = Some(registry);
        self
    }

    /// Following the lake's DRBD nodes: the main lake's adapter at
    /// `admin.qd-lake` once its machine runs DRBD.
    pub fn following_drbd(mut self, drbd: Arc<dyn auth_gateway::LakeDrbdStore>) -> Self {
        self.drbd = Some(drbd);
        self
    }

    /// The name the main lake's adapter is reached at: the lake's stable
    /// name when `machine` runs DRBD (its node said its resource is up),
    /// else its own.
    /// The same admins, the main lake by `qd-lake` once it moved into
    /// pools (core decision 0110).
    pub fn following_moves(mut self, moves: Arc<dyn auth_gateway::LakeMoves>) -> Self {
        self.moves = Some(moves);
        self
    }

    async fn main_name(&self, machine: &auth_gateway::Machine) -> String {
        if let Some(moves) = &self.moves {
            match moves.latest().await {
                Ok(Some(m)) if m.state.switched() => return auth_gateway::LAKE_NAME.to_string(),
                Ok(_) => {}
                Err(e) => tracing::warn!(error = %e, "the lake's moves: the main lake as before"),
            }
        }
        let Some(drbd) = &self.drbd else {
            return machine.name.clone();
        };
        match drbd.nodes().await {
            Ok(nodes)
                if nodes.iter().any(|n| {
                    n.machine_id == machine.id
                        && n.report.as_ref().is_some_and(auth_gateway::reported_up)
                }) =>
            {
                auth_gateway::LAKE_NAME.to_string()
            }
            Ok(_) => machine.name.clone(),
            Err(e) => {
                tracing::warn!(error = %e, "the lake's DRBD nodes: the main lake by its machine's name");
                machine.name.clone()
            }
        }
    }

    /// A lake's adapter at `<prefix><machine>` instead (tests).
    pub fn replica_prefix(mut self, prefix: &'static str) -> Self {
        self.replica_prefix = prefix;
        self
    }

    /// Where a lake's adapter answers, on its machine `node`.
    fn replica_base(&self, node: &str) -> String {
        format!(
            "https://{}{node}:{}",
            self.replica_prefix, self.replica_port
        )
    }

    /// A lake's adapter on `port` instead (tests).
    pub fn replica_port(mut self, port: u16) -> Self {
        self.replica_port = port;
        self
    }

    fn client(&self, lake: &Lake, node: &str) -> Result<LakeAdminClient, String> {
        match lake {
            Lake::Replica => self.client_at(&self.replica_base(node), REPLICA_ROLE),
            Lake::Pool(_) => match &self.main {
                Some(url) => self.client_at(url, crate::lake_admin_client::ADAPTER_ROLE),
                None => Err("no LAKE_ADMIN_URL: the main lake's adapter".into()),
            },
        }
    }

    /// The main lake's adapter now: at `LAKE_ADMIN_URL`, else on the main
    /// lake's approved machine as the registry has it at this call.
    async fn main_client(&self, lake: &Lake) -> Result<LakeAdminClient, LakeError> {
        let (None, Some(registry)) = (&self.main, &self.registry) else {
            return self.client(lake, "").map_err(LakeError::Unavailable);
        };
        let all = registry.list().await;
        let all = all.map_err(|e| LakeError::Unavailable(format!("the machines: {e}")))?;
        let Some(machine) = application::main_lake_machine(&all) else {
            return Err(LakeError::Unavailable(
                "no LAKE_ADMIN_URL and no approved lake machine: the main lake's adapter".into(),
            ));
        };
        let name = self.main_name(machine).await;
        let base = self.replica_base(&name);
        let client = self.client_at(&base, crate::lake_admin_client::ADAPTER_ROLE);
        Ok(client
            .map_err(LakeError::Unavailable)?
            .accepting_any(main_roles(&name)))
    }

    fn client_at(&self, base: &str, role: &'static str) -> Result<LakeAdminClient, String> {
        let (ca, identity) = self.pems.read()?;
        let client = LakeAdminClient::new(base, &ca, &identity)?;
        Ok(client.accepting(role).with_root_keys(self.keys.clone()))
    }
}

/// The roles the main lake's adapter may present: under DRBD its stable
/// name leads to whichever machine holds the lake, the first `lake`
/// machine or, after a switch, a `lake-replica` one.
fn main_roles(name: &str) -> &'static [&'static str] {
    const EITHER: &[&str] = &[crate::lake_admin_client::ADAPTER_ROLE, REPLICA_ROLE];
    const LAKE: &[&str] = &[crate::lake_admin_client::ADAPTER_ROLE];
    if name == auth_gateway::LAKE_NAME {
        EITHER
    } else {
        LAKE
    }
}

impl AdapterLakeAdmins {
    /// What the main lake's adapter says it is (`GET /about`).
    pub async fn main_about(&self) -> Result<contracts::lake_admin::About, LakeError> {
        self.main_client(&Lake::main()).await?.about().await
    }
}

impl LakeAdmins for AdapterLakeAdmins {
    fn for_lake(&self, lake: &Lake, node: &str) -> Arc<dyn LakeAdmin> {
        if matches!(lake, Lake::Pool(_)) && self.main.is_none() && self.registry.is_some() {
            return Arc::new(FoundMain {
                admins: self.clone(),
                lake: lake.clone(),
            });
        }
        match self.client(lake, node) {
            Ok(client) => Arc::new(client),
            Err(e) => Arc::new(NotReached(e)),
        }
    }

    fn on_machine(&self, node: &str) -> Arc<dyn LakeAdmin> {
        let base = self.replica_base(node);
        match self.client_at(&base, crate::lake_admin_client::ADAPTER_ROLE) {
            Ok(client) => Arc::new(client),
            Err(e) => Arc::new(NotReached(e)),
        }
    }
}

/// A lake whose adapter cannot be asked from here: every call says why.
struct NotReached(String);

impl NotReached {
    fn answer<T>(&self) -> Result<T, LakeError> {
        Err(LakeError::Unavailable(self.0.clone()))
    }
}

#[async_trait]
impl LakeAdmin for NotReached {
    async fn ensure_warehouse(
        &self,
        _: &str,
        _: &RetentionRules,
    ) -> Result<WarehouseMade, LakeError> {
        self.answer()
    }

    async fn replicate(&self, _: &str, _: &ReplicaTarget) -> Result<ReplicationState, LakeError> {
        self.answer()
    }

    async fn replication(&self, _: &str) -> Result<ReplicationSync, LakeError> {
        self.answer()
    }

    async fn set_managed_policies(&self, _: &[ManagedPolicy]) -> Result<(), LakeError> {
        self.answer()
    }

    async fn session_policy(&self, _: &LakeGrant) -> Result<SessionPolicy, LakeError> {
        self.answer()
    }

    async fn ensure_credentials(
        &self,
        _: LakeCredentialKind,
        _: Option<&LakeKeys>,
    ) -> Result<LakeKeys, LakeError> {
        self.answer()
    }

    async fn health(&self) -> Result<LakeHealth, LakeError> {
        self.answer()
    }

    async fn ensure_store(&self, _: &str) -> Result<WarehouseMade, LakeError> {
        self.answer()
    }

    async fn ensure_store_user(&self, _: &str, _: &LakeKeys) -> Result<(), LakeError> {
        self.answer()
    }

    async fn pools_state(&self) -> Result<PoolsState, LakeError> {
        self.answer()
    }

    async fn reload_pools(&self, _: &PoolsReload) -> Result<PoolsReloaded, LakeError> {
        self.answer()
    }

    async fn decommission_pool(&self, _: &PoolRef) -> Result<PoolState, LakeError> {
        self.answer()
    }

    async fn cancel_pool_decommission(&self, _: &PoolRef) -> Result<PoolState, LakeError> {
        self.answer()
    }
}

/// The main lake's adapter, found on its approved machine at each call.
struct FoundMain {
    admins: AdapterLakeAdmins,
    lake: Lake,
}

impl FoundMain {
    async fn client(&self) -> Result<LakeAdminClient, LakeError> {
        self.admins.main_client(&self.lake).await
    }
}

#[async_trait]
impl LakeAdmin for FoundMain {
    async fn ensure_warehouse(
        &self,
        name: &str,
        rules: &RetentionRules,
    ) -> Result<WarehouseMade, LakeError> {
        self.client().await?.ensure_warehouse(name, rules).await
    }

    async fn replicate(
        &self,
        name: &str,
        target: &ReplicaTarget,
    ) -> Result<ReplicationState, LakeError> {
        self.client().await?.replicate(name, target).await
    }

    async fn replication(&self, name: &str) -> Result<ReplicationSync, LakeError> {
        self.client().await?.replication(name).await
    }

    async fn set_managed_policies(&self, policies: &[ManagedPolicy]) -> Result<(), LakeError> {
        self.client().await?.set_managed_policies(policies).await
    }

    async fn session_policy(&self, grant: &LakeGrant) -> Result<SessionPolicy, LakeError> {
        self.client().await?.session_policy(grant).await
    }

    async fn ensure_credentials(
        &self,
        kind: LakeCredentialKind,
        held: Option<&LakeKeys>,
    ) -> Result<LakeKeys, LakeError> {
        self.client().await?.ensure_credentials(kind, held).await
    }

    async fn health(&self) -> Result<LakeHealth, LakeError> {
        self.client().await?.health().await
    }

    async fn ensure_store(&self, bucket: &str) -> Result<WarehouseMade, LakeError> {
        self.client().await?.ensure_store(bucket).await
    }

    async fn ensure_store_user(&self, bucket: &str, keys: &LakeKeys) -> Result<(), LakeError> {
        self.client().await?.ensure_store_user(bucket, keys).await
    }

    async fn pools_state(&self) -> Result<PoolsState, LakeError> {
        self.client().await?.pools_state().await
    }

    async fn reload_pools(&self, pools: &PoolsReload) -> Result<PoolsReloaded, LakeError> {
        self.client().await?.reload_pools(pools).await
    }

    async fn decommission_pool(&self, pool: &PoolRef) -> Result<PoolState, LakeError> {
        self.client().await?.decommission_pool(pool).await
    }

    async fn cancel_pool_decommission(&self, pool: &PoolRef) -> Result<PoolState, LakeError> {
        self.client().await?.cancel_pool_decommission(pool).await
    }

    async fn move_inventory(&self) -> Result<MoveInventory, LakeError> {
        self.client().await?.move_inventory().await
    }

    async fn move_replication(&self, on: bool) -> Result<MoveReplication, LakeError> {
        self.client().await?.move_replication(on).await
    }

    async fn move_present(&self, keys: &MoveKeys) -> Result<MoveKeys, LakeError> {
        self.client().await?.move_present(keys).await
    }

    async fn move_settle(&self, settle: &MoveSettle) -> Result<MoveSettled, LakeError> {
        self.client().await?.move_settle(settle).await
    }

    async fn rebalance(&self, start: Option<bool>) -> Result<Rebalance, LakeError> {
        self.client().await?.rebalance(start).await
    }

    async fn buckets(&self) -> Result<application::lake::Buckets, LakeError> {
        self.client().await?.buckets().await
    }

    async fn make_bucket(&self, bucket: &str) -> Result<bool, LakeError> {
        self.client().await?.make_bucket(bucket).await
    }

    async fn set_data_buckets(
        &self,
        buckets: &[String],
        layers: &[String],
    ) -> Result<(), LakeError> {
        self.client().await?.set_data_buckets(buckets, layers).await
    }

    async fn set_layers(
        &self,
        bucket: &str,
        engine: &LakeKeys,
    ) -> Result<application::lake::LayersApplied, LakeError> {
        self.client().await?.set_layers(bucket, engine).await
    }

    async fn layers_namespaces(&self, bucket: &str) -> Result<Vec<String>, LakeError> {
        self.client().await?.layers_namespaces(bucket).await
    }

    async fn drop_layers(&self, bucket: &str, access_key: &str) -> Result<(), LakeError> {
        self.client().await?.drop_layers(bucket, access_key).await
    }

    async fn file_events_target(
        &self,
        target: &contracts::lake_admin::EventsTarget,
    ) -> Result<contracts::lake_admin::EventsTargetState, LakeError> {
        self.client().await?.file_events_target(target).await
    }

    async fn file_events_bucket(
        &self,
        bucket: &str,
        events: &contracts::lake_admin::BucketEvents,
    ) -> Result<contracts::lake_admin::BucketEvents, LakeError> {
        self.client()
            .await?
            .file_events_bucket(bucket, events)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoKeys;

    #[async_trait]
    impl LakeRootKeyStore for NoKeys {
        async fn keys(
            &self,
            _: &Lake,
        ) -> Result<auth_gateway::LakeRootKeys, domain::RepositoryError> {
            Err(domain::RepositoryError::Backend("none".into()))
        }
    }

    #[test]
    fn a_replicas_adapter_is_its_machines_admin_name_on_443() {
        let admins = AdapterLakeAdmins::new(None, "ca", "identity", Arc::new(NoKeys));
        assert_eq!(admins.replica_base("lake-2"), "https://admin.lake-2:443");
        let named = admins.replica_prefix("").replica_port(9);
        assert_eq!(named.replica_base("localhost"), "https://localhost:9");
    }

    #[test]
    fn the_main_lake_by_its_drbd_name_may_be_a_replica_machine() {
        assert_eq!(
            main_roles(auth_gateway::LAKE_NAME),
            &["lake", "lake-replica"]
        );
        assert_eq!(main_roles("lake-1"), &["lake"]);
    }
}
