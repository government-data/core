//! A lake's root keys (decision 0029; 0066 step 11, the user's ruling of
//! 2026-11-13; R3 of 2026-11-29; decision 0078, amendment of 2026-12-01):
//! RustFS needs them to start, so the application makes them, once per
//! lake, and hands them to an approved machine of a lake role with its
//! values. The main lake's adapter derives the replica's admin user from
//! the replica's, which the core sends to replicate. Every time they are
//! handed to a machine it is audited first, never with the keys.

use std::sync::Arc;

use auth_gateway::{Lake, LakeRootKeyStore, MachineRole};

use super::{audit, InstallFileError, MachinesService, Origin};

impl MachinesService {
    /// With the store of the lakes' root keys.
    pub fn with_lake_keys(mut self, keys: Arc<dyn LakeRootKeyStore>) -> Self {
        self.lake_keys = Some(keys);
        self
    }

    /// The root keys of the lake an approved machine of a lake role runs
    /// (ruling R3 of 2026-11-29: the core hands a role its values with its
    /// files): the replica's for `lake-replica`, the main lake's for
    /// `lake` (and for a replica of a lake on DRBD, core decision 0109,
    /// whose disk is a copy of the main lake's); none for any other role or without the store. Audited first,
    /// never with the keys.
    pub async fn machine_root_keys(
        &self,
        machine: &auth_gateway::Machine,
        origin: &Origin,
    ) -> Result<Option<auth_gateway::LakeRootKeys>, InstallFileError> {
        let lake = match machine.role {
            // A replica beside a lake on DRBD is a copy of its disk
            // (core decision 0109): the same lake, the same keys.
            MachineRole::LakeReplica if self.replica_is_drbd_peer(machine).await => Lake::main(),
            MachineRole::LakeReplica => Lake::Replica,
            MachineRole::Lake => Lake::main(),
            _ => return Ok(None),
        };
        let Some(store) = &self.lake_keys else {
            return Ok(None);
        };
        let backend = |e: domain::RepositoryError| InstallFileError::Backend(e.to_string());
        let keys = store.keys(&lake).await.map_err(backend)?;
        let event = audit::lake_keys_given(&lake, machine.role, origin, self.clock.now());
        self.record(event).await.map_err(backend)?;
        Ok(Some(keys))
    }
}
