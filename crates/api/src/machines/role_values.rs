//! What a joined machine's role gets beside its files (quality-sdk decision
//! 0013, settled by ruling R3 of 2026-11-29): each module's plain values
//! (`QD_CORE_NAME`, `QD_CORE_ADDR`, `QD_LAKE_CHECK_URL`, `QD_MACHINE_NAME`,
//! and once a lake machine is approved `QD_LAKE_NAME`, `QD_LAKE_GATE`,
//! `QD_LAKE_WAREHOUSE`; with the OIDC provider `QD_OIDC_ISSUER` and
//! `QD_OIDC_HOST`, quality-sdk decision 0009's amendment of 2026-11-30), and
//! every other live machine's names and address, which the node agent
//! writes as the modules' `hosts.yml` (ruling 106).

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
    /// The OIDC provider's issuer, when the core is one: a role's module
    /// signs people in there (the lake's console).
    pub oidc_issuer: Option<String>,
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
            oidc_issuer: None,
        }
    }

    /// With the OIDC provider's `issuer`, if there is one.
    pub fn with_oidc_issuer(mut self, issuer: Option<String>) -> Self {
        self.oidc_issuer = issuer.filter(|i| !i.trim().is_empty());
        self
    }
}

/// The host of an issuer's URL, for `QD_OIDC_HOST`: no scheme, user, port
/// or path, in lower case; `None` when it has no such host (an IPv6
/// literal among them), so a container can map it to `QD_CORE_ADDR`.
fn issuer_host(issuer: &str) -> Option<String> {
    let (_, rest) = issuer.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = match host.rsplit_once(':') {
        Some((h, port)) if port.bytes().all(|b| b.is_ascii_digit()) => h,
        _ => host,
    };
    let name = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'.';
    (!host.is_empty() && host.bytes().all(name)).then(|| host.to_ascii_lowercase())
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
    if let Some(issuer) = &settings.oidc_issuer {
        values.insert("QD_OIDC_ISSUER".into(), issuer.clone());
        if let Some(host) = issuer_host(issuer) {
            values.insert("QD_OIDC_HOST".into(), host);
        }
    }
    values.extend(lake_values(settings, all).unwrap_or_default());
    values
}

/// The main lake's values (`QD_LAKE_NAME`, `QD_LAKE_GATE`,
/// `QD_LAKE_WAREHOUSE`) once a lake machine is approved: the first by name;
/// none before.
pub fn lake_values(settings: &RoleSettings, all: &[Machine]) -> Option<BTreeMap<String, String>> {
    let mut lakes: Vec<&Machine> = all
        .iter()
        .filter(|m| m.role == MachineRole::Lake && m.state == MachineState::Approved)
        .collect();
    lakes.sort_by(|a, b| a.name.cmp(&b.name));
    let lake = lakes.first()?;
    Some(BTreeMap::from([
        ("QD_LAKE_NAME".into(), lake.name.clone()),
        ("QD_LAKE_GATE".into(), format!("{}:443", lake.name)),
        ("QD_LAKE_WAREHOUSE".into(), settings.warehouse.clone()),
    ]))
}

/// Every live machine but `machine` whose address is known, the master's
/// from `QD_CORE_ADDRESS`, with the names its certificate carries.
pub fn hosts(machine: &Machine, all: &[Machine]) -> Vec<HostOut> {
    hosts_where(all, |m| m["name"] != machine.name.as_str())
}

/// Every live machine but the master (role `app`) whose address is known:
/// the names a module of the master resolves (`GET /updater/v1/machines`).
pub fn master_hosts(all: &[Machine]) -> Vec<HostOut> {
    hosts_where(all, |m| m["role"] != MachineRole::App.as_str())
}

fn hosts_where(all: &[Machine], keep: impl Fn(&serde_json::Value) -> bool) -> Vec<HostOut> {
    crate::machines_v1::live_machines(all)
        .into_iter()
        .filter(|m| keep(m))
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
