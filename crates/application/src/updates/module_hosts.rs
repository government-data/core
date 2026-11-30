//! A module's hosts of the internal domain and the capabilities it
//! provides with their properties, as the update agent tells them in `PUT
//! /updater/v1/modules` (quality-sdk decision 0019 point 6).
//!
//! An internal host `<prefix>.<internal domain>` reaches one of the
//! module's services by TLS passthrough on the master's Traefik; the
//! prefix must be one the installation's CA puts in the master's
//! certificate ([`INTERNAL_HOST_PREFIXES`]), and one module's only. The
//! `metrics` capability's properties say where the core reads the
//! machines' series ([`metrics_url`]), so the core never names a module.

use std::collections::{BTreeMap, BTreeSet};

use auth_gateway::{LOKI_PREFIX, MIMIR_PREFIX, TRINO_PREFIX};
use serde::{Deserialize, Serialize};

use super::InstalledModule;

/// The prefixes a module's internal host may take: those of the master's
/// certificate that no service of the core itself answers.
pub const INTERNAL_HOST_PREFIXES: [&str; 3] = [MIMIR_PREFIX, LOKI_PREFIX, TRINO_PREFIX];
/// The most internal hosts one module declares.
const MAX_HOSTS: usize = 8;
/// The most properties a capability carries, and their size as JSON.
const MAX_PROPERTIES: usize = 32;
const MAX_PROPERTIES_BYTES: usize = 4096;

/// The capability the machines' series come from, and its version.
pub const METRICS_CAPABILITY: &str = "metrics";
pub const METRICS_VERSION: u32 = 1;

/// One of a module's `internal_hosts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InternalHost {
    pub prefix: String,
    pub service: String,
    pub port: u16,
}

/// A capability a module provides, with its version and properties.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvidedCapability {
    pub name: String,
    pub version: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, serde_json::Value>,
}

/// Whether `prefix` (without its `.`) is one a module may take.
pub fn is_internal_prefix(prefix: &str) -> bool {
    INTERNAL_HOST_PREFIXES
        .iter()
        .any(|p| p.strip_suffix('.') == Some(prefix))
}

/// What is wrong with the modules' hosts or capabilities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Refusal {
    /// A prefix the CA does not sign, a bad service or port, too many.
    BadHost(String, String),
    /// A prefix two modules (or one, twice) take.
    TakenHost(String, String),
    /// A capability without a name, version or with too many properties.
    BadCapability(String),
}

/// Check every module's internal hosts (each prefix once in the whole
/// installation) and its capabilities.
pub(super) fn check(modules: &[InstalledModule]) -> Result<(), Refusal> {
    let mut taken = BTreeSet::new();
    for m in modules {
        if m.internal_hosts.len() > MAX_HOSTS {
            return Err(Refusal::BadHost(m.name.clone(), String::new()));
        }
        for h in &m.internal_hosts {
            let ok = is_internal_prefix(&h.prefix)
                && super::module_roles::is_service(&h.service)
                && h.port > 0;
            if !ok {
                return Err(Refusal::BadHost(m.name.clone(), h.prefix.clone()));
            }
            if !taken.insert(h.prefix.as_str()) {
                return Err(Refusal::TakenHost(m.name.clone(), h.prefix.clone()));
            }
        }
        let mut names = BTreeSet::new();
        for c in &m.capabilities {
            let size = serde_json::to_string(&c.properties).map_or(usize::MAX, |s| s.len());
            let ok = super::modules::is_name(&c.name)
                && c.version >= 1
                && names.insert((c.name.as_str(), c.version))
                && c.properties.len() <= MAX_PROPERTIES
                && size <= MAX_PROPERTIES_BYTES;
            if !ok {
                return Err(Refusal::BadCapability(m.name.clone()));
            }
        }
    }
    Ok(())
}

/// Where the core reads the machines' series: `https://<host-prefix>.
/// <internal>/<query-path>` of the first module (by name) that provides
/// `metrics` version 1 with a `host-prefix` it may take and an absolute
/// `query-path`; none without one.
pub fn metrics_url(modules: &[InstalledModule], internal: &str) -> Option<String> {
    let mut providers: Vec<&InstalledModule> = modules.iter().collect();
    providers.sort_by(|a, b| a.name.cmp(&b.name));
    providers.into_iter().find_map(|m| {
        let c = m
            .capabilities
            .iter()
            .find(|c| c.name == METRICS_CAPABILITY && c.version == METRICS_VERSION)?;
        let prefix = c.properties.get("host-prefix")?.as_str()?;
        let path = c.properties.get("query-path")?.as_str()?;
        let plain_path = path.starts_with('/')
            && path.len() <= 255
            && path
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '/' | '-' | '_' | '.'))
            && !path.split('/').any(|s| s == "..");
        (is_internal_prefix(prefix) && plain_path && !internal.is_empty())
            .then(|| format!("https://{prefix}.{internal}{}", path.trim_end_matches('/')))
    })
}

#[cfg(test)]
#[path = "module_hosts_tests.rs"]
mod tests;
