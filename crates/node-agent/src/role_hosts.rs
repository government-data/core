//! A role's `hosts.yml` (ruling 106, settled by R3 of 2026-11-29): a compose
//! override the node agent writes beside each module's `compose.yml`, with
//! an `extra_hosts` entry `<name>:<address>` for every name of every other
//! live machine the core lists, on each of the role's services that has its
//! own network namespace (not one with `network_mode`), since Docker's DNS
//! does not read the host's `/etc/hosts`. Started with `--file compose.yml
//! --file hosts.yml`.

use std::collections::BTreeMap;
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

/// The override's text for `services` of the module whose `compose.yml` is
/// `compose`; a name or address that cannot be written leaves it out.
pub fn override_text(compose: &str, services: &[String], hosts: &[Host]) -> Result<String, String> {
    let file: ComposeFile =
        serde_saphyr::from_str(compose).map_err(|e| format!("compose.yml: {e}"))?;
    let entries: Vec<String> = hosts
        .iter()
        .filter(|h| h.address.parse::<std::net::IpAddr>().is_ok())
        .flat_map(|h| {
            h.names
                .iter()
                .filter(|n| is_dns_name(n))
                .map(move |n| format!("{n}:{}", h.address))
        })
        .collect();
    let mut text = String::from("services:\n");
    let mut any = false;
    for name in services {
        let own = file
            .services
            .get(name)
            .is_some_and(|s| s.network_mode.is_none());
        if !own {
            continue;
        }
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
mod tests {
    use super::*;

    const COMPOSE: &str = "services:\n  worker: { image: w }\n  \
        lake-proxy: { image: p, network_mode: \"service:worker\" }\n";

    fn host(names: &[&str], address: &str) -> Host {
        Host {
            names: names.iter().map(|n| (*n).to_string()).collect(),
            address: address.into(),
        }
    }

    #[test]
    fn each_name_of_each_machine_goes_on_the_services_with_their_own_network() {
        let services = vec!["worker".to_string(), "lake-proxy".to_string()];
        let hosts = [
            host(
                &["qd-master", "lakegate.qd-master", "trino.qd-master"],
                "10.0.0.10",
            ),
            host(&["lake-1", "admin.lake-1"], "10.0.0.11"),
            host(&["bad name"], "10.0.0.12"),
            host(&["lake-2"], "not an address"),
        ];
        let text = override_text(COMPOSE, &services, &hosts).unwrap();
        assert_eq!(
            text,
            "services:\n  worker:\n    extra_hosts:\n      \
             - \"qd-master:10.0.0.10\"\n      - \"lakegate.qd-master:10.0.0.10\"\n      \
             - \"trino.qd-master:10.0.0.10\"\n      - \"lake-1:10.0.0.11\"\n      \
             - \"admin.lake-1:10.0.0.11\"\n"
        );
        let none = override_text(COMPOSE, &services, &[]).unwrap();
        assert_eq!(none, "services:\n  worker:\n    extra_hosts: []\n");
        let only_shared = override_text(COMPOSE, &["lake-proxy".into()], &hosts).unwrap();
        assert_eq!(only_shared, "services: {}\n");
        assert!(override_text("services: [", &services, &hosts).is_err());
    }
}
