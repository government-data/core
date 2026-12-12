//! The main lake as Settings → Lake shows it (decision 0028, "Lake
//! health"; 0066 step 11, the user's ruling 1 of 2026-11-13): today's
//! single RustFS, the replication's source until a pool is installed, its
//! admin keys kept as `pool:main`. It is reached where the application
//! reaches the lake (`LAKE_ENDPOINT`), through its gate; with that empty,
//! at the gate of the main lake's approved machine, found in the registry
//! each time it is asked (decision 0091, point 4, as amended 2026-12-01),
//! the same machine `GET /updater/v1/lake` names. The keys are read by the
//! core's client of the lake's adapter alone (decision 0078).

use auth_gateway::{Lake, Machine, MachineRole, MachineState};
use domain::RepositoryError;

use crate::lake::LakeProbe;

use super::{LakeAdminError, MachinesService};

/// What Settings → Lake says of the main lake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MainLakeState {
    /// The application has no address for the lake: nothing was asked.
    NoAddress,
    /// The lake at `endpoint`, and what it answered.
    Probed { endpoint: String, probe: LakeProbe },
}

/// The main lake's machine: the approved machine of role `lake` first by
/// name, as `GET /updater/v1/lake` and the registry's values name it. With
/// none (the first lake machine of a lake on DRBD taken out and retired,
/// core decision 0109), the approved `lake-replica` first by name: under
/// DRBD a copy of the same disk with the same keys, and the lake is then
/// reached by its stable name whichever machine holds it.
pub fn main_lake_machine(all: &[Machine]) -> Option<&Machine> {
    // A machine of a pool added beside the first is never the main one.
    let first = all
        .iter()
        .filter(|m| m.role == MachineRole::Lake && m.state == MachineState::Approved)
        .min_by(|a, b| (a.pool.is_some(), &a.name).cmp(&(b.pool.is_some(), &b.name)));
    first.or_else(|| {
        all.iter()
            .filter(|m| {
                m.role == MachineRole::LakeReplica
                    && m.state == MachineState::Approved
                    && m.pool.is_none()
            })
            .min_by(|a, b| a.name.cmp(&b.name))
    })
}

/// The base URL of the gate of the lake machine `name`: its name on 443.
pub fn lake_gate_url(name: &str) -> String {
    format!("https://{name}")
}

impl MachinesService {
    /// With where the main lake answers (`LAKE_ENDPOINT`, its gate's base
    /// URL), if the application reaches one.
    pub fn with_main_lake(mut self, endpoint: Option<String>) -> Self {
        self.main_lake = endpoint
            .map(|e| e.trim().trim_end_matches('/').to_string())
            .filter(|e| !e.is_empty());
        self
    }

    /// Where the main lake answers, if set (`LAKE_ENDPOINT`).
    pub fn main_lake(&self) -> Option<&str> {
        self.main_lake.as_deref()
    }

    /// Where the main lake answers now: `LAKE_ENDPOINT` when set, else the
    /// gate of the main lake's approved machine, if there is one.
    pub(super) async fn main_lake_endpoint(&self) -> Result<Option<String>, RepositoryError> {
        if let Some(set) = &self.main_lake {
            return Ok(Some(set.clone()));
        }
        let all = self.registry.list().await?;
        // A lake on DRBD (core decision 0109) by its stable name, which
        // follows the machine holding it.
        if self.lake_runs_drbd().await? {
            return Ok(Some(lake_gate_url(auth_gateway::LAKE_NAME)));
        }
        Ok(main_lake_machine(&all).map(|m| lake_gate_url(&m.name)))
    }

    /// What the main lake's admin API answers now with the kept keys. A
    /// read: nothing is changed or audited.
    pub async fn main_lake_state(&self) -> Result<MainLakeState, LakeAdminError> {
        let api = self.lake_api.as_ref().ok_or(LakeAdminError::Unavailable)?;
        let endpoint = self.main_lake_endpoint().await;
        let endpoint = endpoint.map_err(|e| LakeAdminError::Backend(e.to_string()))?;
        let Some(endpoint) = endpoint else {
            return Ok(MainLakeState::NoAddress);
        };
        let probe = LakeProbe::from(api.for_lake(&Lake::main(), &endpoint).health().await);
        Ok(MainLakeState::Probed { endpoint, probe })
    }
}
