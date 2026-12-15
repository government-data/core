//! A role's `hosts.yml` (ruling 106, settled by R3 of 2026-11-29): a compose
//! override the node agent writes beside each module's `compose.yml`, with
//! an `extra_hosts` entry `<name>:<address>` for every name of every other
//! live machine the core lists, on each of the role's services that has its
//! own network namespace (not one with `network_mode`), since Docker's DNS
//! does not read the host's `/etc/hosts`. Started with `--file compose.yml
//! --file hosts.yml`.
//!
//! A machine joining or retired recreates nothing (load test 2026-12-09,
//! finding 7: every worker's Trino and its lake proxy were recreated, the
//! queries running on them lost): `hosts.yml` is left out of the module's
//! fingerprint, an unchanged module is brought up with `--no-recreate`, and
//! the names reach the running containers in place ([`sync_live`]): each
//! one's hosts file (Docker's `HostsPath`, bind-mounted at `/etc/hosts`,
//! which every resolver reads at each lookup) rewritten with the names in a
//! marked block ([`patched`]), every minute when it does not resolve them
//! as wanted (a container Docker started again rebuilds it from its
//! creation).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Deserialize;

/// Another live machine: its certificate's names and its address.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Host {
    pub names: Vec<String>,
    pub address: String,
}

#[derive(Deserialize)]
struct ComposeFile {
    #[serde(default)]
    services: BTreeMap<String, Service>,
}

#[derive(Deserialize)]
struct Service {
    #[serde(default)]
    network_mode: Option<String>,
}

/// Each name of each machine with its address, `(name, address)`; a name
/// or address that cannot be written is left out.
pub fn entries(hosts: &[Host]) -> Vec<(String, String)> {
    hosts
        .iter()
        .filter(|h| h.address.parse::<std::net::IpAddr>().is_ok())
        .flat_map(|h| {
            h.names
                .iter()
                .filter(|n| is_dns_name(n))
                .map(move |n| (n.clone(), h.address.clone()))
        })
        .collect()
}

/// Those of `services` with their own network namespace in `compose`: the
/// ones that get the names.
pub fn own_network(compose: &str, services: &[String]) -> Result<Vec<String>, String> {
    let file: ComposeFile =
        serde_saphyr::from_str(compose).map_err(|e| format!("compose.yml: {e}"))?;
    Ok(services
        .iter()
        .filter(|name| {
            file.services
                .get(name.as_str())
                .is_some_and(|s| s.network_mode.is_none())
        })
        .cloned()
        .collect())
}

/// The override's text for `services` of the module whose `compose.yml` is
/// `compose`; a name or address that cannot be written leaves it out.
pub fn override_text(compose: &str, services: &[String], hosts: &[Host]) -> Result<String, String> {
    let entries: Vec<String> = entries(hosts)
        .into_iter()
        .map(|(n, a)| format!("{n}:{a}"))
        .collect();
    let mut text = String::from("services:\n");
    let mut any = false;
    for name in own_network(compose, services)? {
        any = true;
        text.push_str(&format!("  {name}:\n    extra_hosts:"));
        if entries.is_empty() {
            text.push_str(" []\n");
        } else {
            text.push('\n');
            for e in &entries {
                text.push_str(&format!("      - \"{e}\"\n"));
            }
        }
    }
    if !any {
        text = "services: {}\n".into();
    }
    Ok(text)
}

/// Write `hosts.yml` into the module's folder `dir`.
pub fn write(dir: &Path, services: &[String], hosts: &[Host]) -> Result<(), String> {
    let compose = std::fs::read_to_string(dir.join("compose.yml"))
        .map_err(|e| format!("compose.yml: {e}"))?;
    let text = override_text(&compose, services, hosts)?;
    std::fs::write(dir.join("hosts.yml"), text).map_err(|e| format!("hosts.yml: {e}"))
}

/// The names `<dir>/hosts.yml` gives now (any service); none when it is
/// missing or cannot be read.
pub fn names_in(dir: &Path) -> BTreeSet<String> {
    #[derive(Deserialize)]
    struct File {
        #[serde(default)]
        services: Option<BTreeMap<String, Hosts>>,
    }
    #[derive(Deserialize)]
    struct Hosts {
        #[serde(default)]
        extra_hosts: Vec<String>,
    }
    let Ok(text) = std::fs::read_to_string(dir.join("hosts.yml")) else {
        return BTreeSet::new();
    };
    let Ok(file) = serde_saphyr::from_str::<File>(&text) else {
        return BTreeSet::new();
    };
    file.services
        .unwrap_or_default()
        .values()
        .flat_map(|s| s.extra_hosts.iter())
        .filter_map(|e| e.split_once(':').map(|(n, _)| n.to_ascii_lowercase()))
        .collect()
}

/// The first and last lines of the names qd-node writes into a
/// container's hosts file.
pub const BEGIN: &str = "# Government Data: the other machines (qd-node)";
pub const END: &str = "# Government Data: end of the other machines";

/// A container's hosts file `current` with `entries` as the other
/// machines' names: every line naming one of `managed` (names written
/// before), of `entries` or of the block written earlier is taken out, then
/// the block of `entries` added at the end; Docker's own lines (localhost,
/// the container's address, the compose file's own `extra_hosts`) stay.
/// `None` when `current` already resolves those names as `entries` say,
/// and no other: nothing to write.
pub fn patched(
    current: &str,
    entries: &[(String, String)],
    managed: &BTreeSet<String>,
) -> Option<String> {
    let names = |line: &str| -> Vec<String> {
        let line = line.split('#').next().unwrap_or_default();
        line.split_whitespace()
            .skip(1)
            .map(str::to_ascii_lowercase)
            .collect()
    };
    let mut managed = managed.clone();
    let mut inside = false;
    for line in current.lines() {
        if line == BEGIN {
            inside = true;
        } else if line == END {
            inside = false;
        } else if inside {
            managed.extend(names(line));
        }
    }
    managed.extend(entries.iter().map(|(n, _)| n.to_ascii_lowercase()));
    // What the file resolves now: the first line naming each name.
    let mut now: BTreeMap<String, String> = BTreeMap::new();
    for line in current.lines() {
        let Some(address) = line
            .split('#')
            .next()
            .and_then(|l| l.split_whitespace().next())
        else {
            continue;
        };
        for n in names(line) {
            if managed.contains(&n) {
                now.entry(n).or_insert_with(|| address.to_string());
            }
        }
    }
    let wanted: BTreeMap<String, String> = entries
        .iter()
        .map(|(n, a)| (n.to_ascii_lowercase(), a.clone()))
        .collect();
    if now == wanted {
        return None;
    }
    let mut out = String::new();
    let mut inside = false;
    for line in current.lines() {
        if line == BEGIN {
            inside = true;
            continue;
        }
        if inside {
            inside = line != END;
            continue;
        }
        if names(line).iter().any(|n| managed.contains(n)) {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    if !entries.is_empty() {
        out.push_str(BEGIN);
        out.push('\n');
        for (name, address) in entries {
            out.push_str(&format!("{address}\t{name}\n"));
        }
        out.push_str(END);
        out.push('\n');
    }
    Some(out)
}

/// `text` written over `file` in place: the same file (inode), which the
/// container's `/etc/hosts` is a bind mount of.
fn write_in_place(file: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(file)?;
    f.write_all(text.as_bytes())?;
    f.flush()
}

/// The other machines' names written into the hosts file of each running
/// container of `modules` (name and the role's services; their folders
/// under `root`) that gets them and does not resolve them as `hosts` say;
/// `before` holds, per module, the names its `hosts.yml` gave before the
/// last round wrote it (taken out too). Nothing is recreated. A failure is
/// logged; the next minute tries again.
pub async fn sync_live(
    docker: &dyn crate::registry::Docker,
    root: &Path,
    modules: &[(String, Vec<String>)],
    hosts: &[Host],
    before: &BTreeMap<String, BTreeSet<String>>,
) {
    let entries = entries(hosts);
    let none = BTreeSet::new();
    for (module, services) in modules {
        let dir = root.join(module);
        let Ok(compose) = std::fs::read_to_string(dir.join("compose.yml")) else {
            continue;
        };
        let own = match own_network(&compose, services) {
            Ok(own) if !own.is_empty() => own,
            Ok(_) => continue,
            Err(e) => {
                tracing::warn!(%module, "the other machines' names, in place: {e}");
                continue;
            }
        };
        let files = match docker.hosts_files(module).await {
            Ok(files) => files,
            Err(e) => {
                tracing::warn!(%module, "the other machines' names, in place: {e}");
                continue;
            }
        };
        let managed = before.get(module).unwrap_or(&none);
        for (service, file) in files.iter().filter(|(s, _)| own.contains(s)) {
            let current = match std::fs::read_to_string(file) {
                Ok(c) => c,
                Err(e) => {
                    tracing::warn!(%module, %service, "its hosts file {}: {e}", file.display());
                    continue;
                }
            };
            let Some(text) = patched(&current, &entries, managed) else {
                continue;
            };
            match write_in_place(file, &text) {
                Ok(()) => tracing::info!(
                    %module,
                    %service,
                    names = entries.len(),
                    "the other machines' names written into its running container (not recreated)"
                ),
                Err(e) => {
                    tracing::warn!(%module, %service, "its hosts file {}: {e}", file.display());
                }
            }
        }
    }
}

fn is_dns_name(name: &str) -> bool {
    name.len() <= 253
        && name.split('.').all(|l| {
            (1..=63).contains(&l.len())
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

#[cfg(test)]
mod tests;
