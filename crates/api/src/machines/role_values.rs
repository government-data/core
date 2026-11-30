//! What a joined machine's role gets beside its files (quality-sdk decision
//! 0013, settled by ruling R3 of 2026-11-29): each module's plain values
//! (`QD_CORE_NAME`, `QD_CORE_ADDR`, `QD_LAKE_CHECK_URL`, `QD_MACHINE_NAME`,
//! and once a lake machine is approved `QD_LAKE_NAME`, `QD_LAKE_GATE`,
//! `QD_LAKE_WAREHOUSE`), and every other live machine's names and address,
//! which the node agent writes as the modules' `hosts.yml` (ruling 106).

use std::collections::BTreeMap;

use auth_gateway::{Machine, MachineRole, MachineState};
use serde::Serialize;
use utoipa::ToSchema;

/// The lake check's path on the master's `lakegate.<name>` (core #260).
const LAKE_CHECK_PATH: &str = "/api/internal/machines/lake/check";

/// The installation's values the core hands a role, set by `server`.
#[derive(Debug, Clone, Default)]
pub struct RoleSettings {
    /// The master's machine name (`INTERNAL_DOMAIN`).
    pub core_name: Option<String>,
    /// The lake warehouse the platform's jobs use.
    pub warehouse: String,
}

impl RoleSettings {
    /// `INTERNAL_DOMAIN` from the environment, and `warehouse`.
    pub fn from_env(warehouse: &str) -> Self {
        let core_name = std::env::var("INTERNAL_DOMAIN")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        Self {
            core_name,
            warehouse: warehouse.to_string(),
        }
    }
}

/// A live machine another one resolves: its certificate's names and its
/// address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct HostOut {
    pub names: Vec<String>,
    pub address: String,
}

/// The plain values every module of `machine`'s role gets.
pub fn values(
    settings: &RoleSettings,
    machine: &Machine,
    all: &[Machine],
) -> BTreeMap<String, String> {
    let mut values = BTreeMap::new();
    values.insert("QD_MACHINE_NAME".to_string(), machine.name.clone());
    if let Some(core) = &settings.core_name {
        values.insert("QD_CORE_NAME".into(), core.clone());
        values.insert(
            "QD_LAKE_CHECK_URL".into(),
            format!("https://lakegate.{core}{LAKE_CHECK_PATH}"),
        );
    }
    if let Some(address) = crate::machines_v1::core_address() {
        values.insert("QD_CORE_ADDR".into(), address);
    }
    let mut lakes: Vec<&Machine> = all
        .iter()
        .filter(|m| m.role == MachineRole::Lake && m.state == MachineState::Approved)
        .collect();
    lakes.sort_by(|a, b| a.name.cmp(&b.name));
    if let Some(lake) = lakes.first() {
        values.insert("QD_LAKE_NAME".into(), lake.name.clone());
        values.insert("QD_LAKE_GATE".into(), format!("{}:443", lake.name));
        values.insert("QD_LAKE_WAREHOUSE".into(), settings.warehouse.clone());
    }
    values
}

/// Every live machine but `machine` whose address is known, the master's
/// from `QD_CORE_ADDRESS`, with the names its certificate carries.
pub fn hosts(machine: &Machine, all: &[Machine]) -> Vec<HostOut> {
    crate::machines_v1::live_machines(all)
        .into_iter()
        .filter(|m| m["name"] != machine.name.as_str())
        .filter_map(|m| {
            let address = m["address"].as_str()?.to_string();
            let names = m["names"]
                .as_array()?
                .iter()
                .filter_map(|n| n.as_str().map(str::to_string))
                .collect();
            Some(HostOut { names, address })
        })
        .collect()
}

#[cfg(test)]
#[path = "role_values_tests.rs"]
mod tests;
