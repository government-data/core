//! What a joined machine's role gets beside its files (quality-sdk decision
//! 0013, settled by ruling R3 of 2026-11-29): each module's plain values
//! (`QD_CORE_NAME`, `QD_CORE_ADDR`, `QD_LAKE_CHECK_URL`, `QD_MACHINE_NAME`,
//! and once a lake machine is approved `QD_LAKE_NAME`, `QD_LAKE_GATE`,
//! `QD_LAKE_WAREHOUSE`; with the OIDC provider `QD_OIDC_ISSUER` and
//! `QD_OIDC_HOST`, quality-sdk decision 0009's amendment of 2026-11-30), and
//! every other live machine's names and address, which the node agent
//! writes as the modules' `hosts.yml` (ruling 106).

use std::collections::BTreeMap;

use auth_gateway::{Machine, MachineRole, LAKE_ADMIN_PREFIX, LAKE_NAME};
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
    lake: &LakeReach,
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
    values.extend(lake_values(settings, all, lake).unwrap_or_default());
    values
}

/// Where the lake is reached (core decisions 0109, 0110): with its disk
/// under DRBD, by its stable name `qd-lake` at `address` (its floating
/// address, or the machine holding it now); once moved into pools, by the
/// same name at a node of its pools, and every serving node by a name of
/// its own (`qd-lake-n1` …, [`LAKE_SLOT_PREFIX`]) for the lake proxies to
/// spread over and fail over; else (`address` none) by the main lake
/// machine's own name, as before.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LakeReach {
    pub address: Option<String>,
    /// The pools' serving nodes' addresses, in order.
    pub slots: Vec<String>,
}

/// The names of the pools' serving nodes: `qd-lake-n1`, `qd-lake-n2`, ….
pub const LAKE_SLOT_PREFIX: &str = "qd-lake-n";

impl LakeReach {
    /// Where the lake is reached now, from the machines `all` and the
    /// lake's DRBD nodes or pools.
    pub async fn now(
        machines: &application::MachinesService,
        all: &[Machine],
    ) -> Result<Self, domain::RepositoryError> {
        let slots = machines.lake_pool_addresses(all).await?;
        if let Some(first) = slots.first() {
            return Ok(Self {
                address: Some(first.clone()),
                slots,
            });
        }
        Ok(Self {
            address: machines.lake_drbd_address(all).await?,
            slots: Vec::new(),
        })
    }
}

/// The main lake's values (`QD_LAKE_NAME`, `QD_LAKE_GATE`,
/// `QD_LAKE_WAREHOUSE`) once a lake machine is approved: its stable name
/// when the lake runs DRBD, else the first lake machine's by name; none
/// before.
pub fn lake_values(
    settings: &RoleSettings,
    all: &[Machine],
    lake: &LakeReach,
) -> Option<BTreeMap<String, String>> {
    let main = application::main_lake_machine(all)?;
    let name = match &lake.address {
        Some(_) => LAKE_NAME.to_string(),
        None => main.name.clone(),
    };
    Some(BTreeMap::from([
        ("QD_LAKE_GATE".into(), format!("{name}:443")),
        ("QD_LAKE_NAME".into(), name),
        ("QD_LAKE_WAREHOUSE".into(), settings.warehouse.clone()),
    ]))
}

/// Every live machine but `machine` whose address is known, the master's
/// from `QD_CORE_ADDRESS`, with the names its certificate carries, and the
/// lake's stable name at the lake's address.
pub fn hosts(machine: &Machine, all: &[Machine], lake: &LakeReach) -> Vec<HostOut> {
    hosts_where(all, lake, |m| m["name"] != machine.name.as_str())
}

/// Every live machine but the master (role `app`) whose address is known:
/// the names a module of the master resolves (`GET /updater/v1/machines`).
pub fn master_hosts(all: &[Machine], lake: &LakeReach) -> Vec<HostOut> {
    hosts_where(all, lake, |m| m["role"] != MachineRole::App.as_str())
}

/// The names that follow the lake, not one machine (every lake machine's
/// certificate carries them).
fn lake_names() -> [String; 2] {
    [
        LAKE_NAME.to_string(),
        format!("{LAKE_ADMIN_PREFIX}{LAKE_NAME}"),
    ]
}

fn hosts_where(
    all: &[Machine],
    lake: &LakeReach,
    keep: impl Fn(&serde_json::Value) -> bool,
) -> Vec<HostOut> {
    let stable = lake_names();
    let mut hosts: Vec<HostOut> = crate::machines_v1::live_machines(all)
        .into_iter()
        .filter(|m| keep(m))
        .filter_map(|m| {
            let address = m["address"].as_str()?.to_string();
            let names = m["names"]
                .as_array()?
                .iter()
                .filter_map(|n| n.as_str().map(str::to_string))
                .filter(|n| !stable.contains(n))
                .collect();
            Some(HostOut { names, address })
        })
        .collect();
    if let Some(address) = &lake.address {
        hosts.push(HostOut {
            names: stable.to_vec(),
            address: address.clone(),
        });
    }
    for (i, address) in lake.slots.iter().enumerate() {
        hosts.push(HostOut {
            names: vec![format!("{LAKE_SLOT_PREFIX}{}", i + 1)],
            address: address.clone(),
        });
    }
    hosts
}

#[cfg(test)]
#[path = "role_values_tests.rs"]
mod tests;
