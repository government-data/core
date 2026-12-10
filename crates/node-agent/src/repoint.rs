//! `qd-node repoint ADDRESS` (sdk decision 0034, amendment of 2026-12-10):
//! a joined machine pointed at its master's new address, with no join.
//!
//! A master restored from its copy on a new server keeps the installation's
//! CA, names and records; only its address may change. A joined machine
//! reaches it by name (`QD_INTERNAL_URL`'s host, `lakegate.` and `trino.`
//! of it, and the public entry point's), which the host resolves through
//! `/etc/hosts` or the DNS. Run by a person on the machine, as root:
//!
//! 1. the machine's own trust decides: over HTTPS to ADDRESS under the
//!    internal name, trusting the installation's CA alone (`ca.crt`) and
//!    presenting the machine's certificate, `GET
//!    /internal/machines/role-state` must answer 200, which only a core of
//!    this installation that knows this machine and its certificate does;
//!    anything else changes nothing;
//! 2. each line of the hosts file naming one of the master's names gets
//!    ADDRESS (the names it lacks on a line of their own, marked), the file
//!    written aside and renamed, the old one kept as `<file>.qd-repoint`;
//! 3. the node agent is restarted (`systemctl restart qd-node`): it then
//!    asks the core there, takes the role again with the core's new address
//!    (`QD_CORE_ADDR`) and writes the names into its containers.
//!
//! When the names come from the DNS rather than the hosts file, the lines
//! written here take precedence on this machine; the DNS should be changed
//! too (the command says so).

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where the systemd unit's settings are.
pub const ENV_FILE: &str = "/etc/qd-node/qd-node.env";
/// The hosts file.
pub const HOSTS_FILE: &str = "/etc/hosts";
/// What marks a line this command added.
const MARK: &str = "# qd-node repoint";

/// What the command needs from the agent's settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub agent_dir: PathBuf,
    /// `https://<internal name>[:port]/api`.
    pub internal_url: String,
    pub internal_host: String,
    pub port: u16,
    /// Every name of the master the machine reaches.
    pub names: Vec<String>,
}

/// `KEY=VALUE` lines of an environment file (comments and blanks skipped,
/// quotes taken off).
pub fn parse_env(text: &str) -> Vec<(String, String)> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| {
            let v = v.trim();
            let v = v
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .unwrap_or(v);
            (k.trim().to_string(), v.to_string())
        })
        .collect()
}

/// The host and port of `https://host[:port]/…`.
fn host_port(url: &str) -> Option<(String, u16)> {
    let rest = url.strip_prefix("https://")?;
    let authority = rest.split('/').next()?;
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.contains(']') || h.ends_with(']') => (h, p.parse().ok()?),
        _ => (authority, 443),
    };
    (!host.is_empty()).then(|| (host.to_ascii_lowercase(), port))
}

/// The target from the settings `env`.
pub fn target(env: &[(String, String)]) -> Result<Target, String> {
    let get = |k: &str| {
        env.iter()
            .rev()
            .find(|(key, v)| key == k && !v.is_empty())
            .map(|(_, v)| v.clone())
    };
    let agent_dir = get("QD_AGENT_DIR").ok_or("QD_AGENT_DIR is not set")?;
    let internal_url = get("QD_INTERNAL_URL").ok_or("QD_INTERNAL_URL is not set")?;
    let (internal_host, port) = host_port(&internal_url)
        .ok_or_else(|| format!("QD_INTERNAL_URL {internal_url:?} is not https://host/…"))?;
    let mut names = vec![
        internal_host.clone(),
        format!("lakegate.{internal_host}"),
        format!("trino.{internal_host}"),
    ];
    if let Some((public, _)) = get("QD_PUBLIC_URL").as_deref().and_then(host_port) {
        if !names.contains(&public) {
            names.push(public);
        }
    }
    Ok(Target {
        agent_dir: agent_dir.into(),
        internal_url: internal_url.trim_end_matches('/').to_string(),
        internal_host,
        port,
        names,
    })
}

/// The hosts file with `names` at `address`: every line naming one of them
/// gets the address (a line naming others too is split: those keep theirs);
/// the names no line had are added on a marked line. Whether anything
/// changed, and the new text.
pub fn rewrite_hosts(text: &str, names: &[String], address: IpAddr) -> (bool, String) {
    let ours = |n: &str| names.iter().any(|m| m.eq_ignore_ascii_case(n));
    let mut out = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut changed = false;
    for line in text.lines() {
        let (body, comment) = match line.split_once('#') {
            Some((b, c)) => (b, Some(c)),
            None => (line, None),
        };
        let mut words = body.split_whitespace();
        let Some(addr) = words.next() else {
            out.push(line.to_string());
            continue;
        };
        let hosts: Vec<&str> = words.collect();
        let (mine, others): (Vec<&str>, Vec<&str>) = hosts.iter().partition(|h| ours(h));
        if mine.is_empty() {
            out.push(line.to_string());
            continue;
        }
        seen.extend(mine.iter().map(|h| h.to_ascii_lowercase()));
        if addr.parse::<IpAddr>().ok() == Some(address) && others.is_empty() {
            out.push(line.to_string());
            continue;
        }
        changed = true;
        if !others.is_empty() {
            let mut kept = format!("{addr} {}", others.join(" "));
            if let Some(c) = comment {
                kept.push_str(&format!(" #{c}"));
            }
            out.push(kept);
        }
        out.push(format!("{address} {} {MARK}", mine.join(" ")));
    }
    let missing: Vec<&String> = names
        .iter()
        .filter(|n| !seen.iter().any(|s| s.eq_ignore_ascii_case(n)))
        .collect();
    if !missing.is_empty() {
        changed = true;
        let missing: Vec<&str> = missing.iter().map(|s| s.as_str()).collect();
        out.push(format!("{address} {} {MARK}", missing.join(" ")));
    }
    let mut text = out.join("\n");
    text.push('\n');
    (changed, text)
}

/// Step 1: the core at `address` answers this machine under its internal
/// name, trusting the installation's CA alone.
pub async fn check(target: &Target, address: IpAddr) -> Result<(), String> {
    use reqwest::{Certificate, Client, Identity};
    let store = crate::store::FileStore::open(&target.agent_dir)
        .map_err(|e| format!("{}: {e}", target.agent_dir.display()))?;
    let (identity, ca) = crate::restart::identity(&store)?;
    let identity = Identity::from_pem(identity.bundle().as_bytes()).map_err(|e| e.to_string())?;
    let client = Client::builder()
        .timeout(Duration::from_secs(20))
        .https_only(true)
        .tls_built_in_root_certs(false)
        .add_root_certificate(Certificate::from_pem(ca.as_bytes()).map_err(|e| e.to_string())?)
        .identity(identity)
        .resolve(&target.internal_host, SocketAddr::new(address, target.port))
        .build()
        .map_err(|e| e.to_string())?;
    let url = format!("{}/internal/machines/role-state", target.internal_url);
    let answer = client.get(&url).send().await.map_err(|e| {
        format!(
            "{address}:{} did not answer as this installation's core under {} with its CA \
             ({e}): nothing was changed",
            target.port, target.internal_host
        )
    })?;
    match answer.status().as_u16() {
        200 => Ok(()),
        401 | 403 => Err(format!(
            "the core at {address} refused this machine's certificate ({}): it is not this \
             installation's core, or this machine was retired there; nothing was changed",
            answer.status()
        )),
        other => Err(format!(
            "the core at {address} answered {other}: try again once it runs; nothing was \
             changed"
        )),
    }
}

/// The whole command: what was done, one line each.
pub async fn run(args: &[String]) -> Result<Vec<String>, String> {
    const USAGE: &str = "usage: qd-node repoint ADDRESS [--env FILE] [--hosts FILE] [--no-restart]";
    let (mut address, mut env_file, mut hosts_file, mut restart) = (
        None,
        PathBuf::from(ENV_FILE),
        PathBuf::from(HOSTS_FILE),
        true,
    );
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--env" => env_file = it.next().ok_or(USAGE)?.into(),
            "--hosts" => hosts_file = it.next().ok_or(USAGE)?.into(),
            "--no-restart" => restart = false,
            other if address.is_none() && !other.starts_with('-') => {
                address = Some(
                    other
                        .parse::<IpAddr>()
                        .map_err(|_| format!("{other:?} is not an IP address"))?,
                );
            }
            _ => return Err(USAGE.into()),
        }
    }
    let address = address.ok_or(USAGE)?;
    let env =
        std::fs::read_to_string(&env_file).map_err(|e| format!("{}: {e}", env_file.display()))?;
    let target = target(&parse_env(&env))?;
    check(&target, address).await?;
    let mut lines = vec![format!(
        "the core at {address} answers this machine under {} with the installation's CA",
        target.internal_host
    )];
    let old = std::fs::read_to_string(&hosts_file)
        .map_err(|e| format!("{}: {e}", hosts_file.display()))?;
    let (changed, new) = rewrite_hosts(&old, &target.names, address);
    if changed {
        write_hosts(&hosts_file, &old, &new)?;
        lines.push(format!(
            "{}: {} at {address} (the old file kept as {}.qd-repoint)",
            hosts_file.display(),
            target.names.join(", "),
            hosts_file.display()
        ));
        lines.push("if the DNS gives these names, point them at the new address there too".into());
    } else {
        lines.push(format!(
            "{}: {} already at {address}",
            hosts_file.display(),
            target.names.join(", ")
        ));
    }
    if restart {
        let status = std::process::Command::new("systemctl")
            .args(["restart", "qd-node.service"])
            .status()
            .map_err(|e| format!("systemctl restart qd-node: {e}"))?;
        if !status.success() {
            return Err(format!("systemctl restart qd-node: {status}"));
        }
        lines.push(
            "qd-node restarted: it takes the role again with the new address within a minute"
                .into(),
        );
    }
    Ok(lines)
}

/// The hosts file replaced by `new`, the `old` kept beside it, keeping its
/// mode.
fn write_hosts(file: &Path, old: &str, new: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let what = |e: std::io::Error| format!("{}: {e}", file.display());
    let mode = std::fs::metadata(file)
        .map(|m| m.permissions().mode() & 0o7777)
        .unwrap_or(0o644);
    let kept = PathBuf::from(format!("{}.qd-repoint", file.display()));
    std::fs::write(&kept, old).map_err(what)?;
    let tmp = PathBuf::from(format!("{}.qd-repoint.new", file.display()));
    std::fs::write(&tmp, new).map_err(what)?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode)).map_err(what)?;
    std::fs::rename(&tmp, file).map_err(what)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> Vec<(String, String)> {
        parse_env(
            "QD_AGENT_DIR=/var/lib/qd-node\nQD_PUBLIC_URL=https://qd.test/api\n\
             QD_INTERNAL_URL=\"https://qd-master/api\"\n# comment\nQD_JOIN_TOKEN=x\n",
        )
    }

    #[test]
    fn the_masters_names_come_from_the_settings() {
        let t = target(&env()).unwrap();
        assert_eq!(t.internal_host, "qd-master");
        assert_eq!(t.port, 443);
        assert_eq!(t.internal_url, "https://qd-master/api");
        assert_eq!(
            t.names,
            [
                "qd-master",
                "lakegate.qd-master",
                "trino.qd-master",
                "qd.test"
            ]
        );
        let other = parse_env("QD_AGENT_DIR=/a\nQD_INTERNAL_URL=https://m.example:8443/api");
        let t = target(&other).unwrap();
        assert_eq!((t.internal_host.as_str(), t.port), ("m.example", 8443));
        assert_eq!(t.names.len(), 3);
        assert!(target(&parse_env("QD_AGENT_DIR=/a")).is_err());
    }

    #[test]
    fn the_hosts_lines_of_the_master_get_the_new_address_and_others_stay() {
        let names = target(&env()).unwrap().names;
        let hosts = "127.0.0.1 localhost\n\
                     10.80.0.10 qd-master qd.test lakegate.qd-master trino.qd-master\n\
                     10.80.0.12 trino-worker\n";
        let new: IpAddr = "10.80.0.20".parse().unwrap();
        let (changed, text) = rewrite_hosts(hosts, &names, new);
        assert!(changed);
        assert_eq!(
            text,
            "127.0.0.1 localhost\n\
             10.80.0.20 qd-master qd.test lakegate.qd-master trino.qd-master # qd-node repoint\n\
             10.80.0.12 trino-worker\n"
        );
        // Again: nothing to do.
        let (changed, again) = rewrite_hosts(&text, &names, new);
        assert!(!changed);
        assert_eq!(again, text);
    }

    #[test]
    fn a_shared_line_is_split_and_missing_names_are_added() {
        let names = target(&env()).unwrap().names;
        let hosts = "10.0.0.5 qd-master other-box # by IT\n";
        let new: IpAddr = "10.0.0.9".parse().unwrap();
        let (changed, text) = rewrite_hosts(hosts, &names, new);
        assert!(changed);
        assert_eq!(
            text,
            "10.0.0.5 other-box # by IT\n\
             10.0.0.9 qd-master # qd-node repoint\n\
             10.0.0.9 lakegate.qd-master trino.qd-master qd.test # qd-node repoint\n"
        );
        let (changed, text) = rewrite_hosts("", &names, new);
        assert!(changed);
        assert_eq!(
            text,
            "10.0.0.9 qd-master lakegate.qd-master trino.qd-master qd.test # qd-node repoint\n"
        );
    }

    #[tokio::test]
    async fn an_address_without_the_core_changes_nothing() {
        let dir = std::env::temp_dir().join(format!("qd-repoint-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let env = dir.join("env");
        std::fs::write(
            &env,
            format!(
                "QD_AGENT_DIR={}\nQD_INTERNAL_URL=https://qd-master/api\n",
                dir.display()
            ),
        )
        .unwrap();
        let hosts = dir.join("hosts");
        std::fs::write(&hosts, "10.0.0.1 qd-master\n").unwrap();
        let args: Vec<String> = [
            "127.0.0.1",
            "--env",
            env.to_str().unwrap(),
            "--hosts",
            hosts.to_str().unwrap(),
            "--no-restart",
        ]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
        // No certificate in the agent's directory: refused before anything.
        assert!(run(&args).await.is_err());
        assert_eq!(
            std::fs::read_to_string(&hosts).unwrap(),
            "10.0.0.1 qd-master\n"
        );
        assert!(run(&["not-an-ip".into()]).await.is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
