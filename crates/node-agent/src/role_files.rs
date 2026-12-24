//! The files of each module a machine's role runs (quality-sdk decision
//! 0013, contract e), as the core hands them with the registry token: put
//! under `<root>/<module>/`, each checked against its SHA-256 first. A
//! module's files are written into `<module>.new` and, only once every file
//! checked, moved into the module's folder one by one (each renamed over
//! the one before it, on the same file system), so a bad answer leaves the
//! files in use as they were. The module's folder and its subfolders are
//! never replaced: a container bind mounts them (the lake proxy's
//! `./proxy`), and a folder swapped under it would leave the container on
//! the old one, deleted, until it is recreated (a renewal then not read:
//! every lake read refused). A file whose bytes, mode and owner did not
//! change is left as it is; one the answer no longer has is removed. A
//! file the core marks executable (a
//! script a service runs as its entry point) is written 0755, any other
//! 0644. The role's `env` (its `IMAGE_*` values,
//! not secret) becomes the module's `.env`, which compose reads from the
//! project directory (0013, contract d). The role's secrets go to
//! `secrets/<name>`, 0400 and owned by the role's `uid`, beside it (0013;
//! ruling 96, ruling C1): a module's compose file reads them from
//! `./secrets`. A value is never logged or printed.
//!
//! An answer with no secrets for a module keeps the `secrets/` already on
//! disk as it is (WARN): the core holds them in memory only, so after its
//! restart, or while the master's agent has not handed them again, it
//! answers none for a while; removing them then stopped the services that
//! read them at every round (the worker's lake proxy, 2026-12-11). The
//! agent hands a role's secrets all or none (sdk `role_secrets`), so an
//! answer with some is the whole set: each value replaces the one on disk
//! (a rotation) and a name it no longer has is removed (the module's
//! version stopped declaring it). They go away with the module's folder
//! when the module or the role is no longer handed
//! ([`crate::registry`]'s `drop_gone`).
//!
//! The node's own values join the role's (ruling R3 of 2026-11-29):
//! `QD_MACHINE_DIR` (the module's copy of the machine's certificate, owned
//! by the role's `uid`: [`crate::machine_copies`], ruling C1) and
//! `QD_SECRETS_DIR` (the module's `secrets/`); the `.env` is 0600, as a lake
//! role's root keys are in it. Beside it, `hosts.yml` ([`crate::role_hosts`]).
//! With them, `QD_DOCKER_GID`: the group owning this host's Docker socket,
//! for a service that reads it without root (quality-sdk decision 0019,
//! ruled 2026-11-30); left out when the socket cannot be read, so the
//! module keeps its own default. The same for `QD_JOURNAL_GID`, the group
//! owning the host's persistent journal, where the observability module's
//! collector reads qd-node's own lines (sdk decision 0027). And the data
//! drives qd-join prepared (`QD_DRIVES`, how many, mounted as 1 to N under
//! `QD_DRIVES_DIR`; the lake's RustFS keeps its data there), from qd-node's
//! own environment ([`Drives::from_env`]).

use std::collections::BTreeMap;
use std::path::{Component, Path};

use base64::Engine as _;
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// A module of the role, as the core names it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RoleModule {
    pub name: String,
    pub version: String,
    pub services: Vec<String>,
    #[serde(default)]
    pub files: Vec<RoleFile>,
    /// The role's plain variables, written as the module's `.env`.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// The role's secrets, by file name.
    #[serde(default)]
    pub secrets: BTreeMap<String, SecretValue>,
    /// The uid the module's containers run as (0, root's, from a core that
    /// does not say).
    #[serde(default)]
    pub uid: u32,
}

/// A secret's value: its `Debug` shows none of it.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct SecretValue(String);

impl std::fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[secret]")
    }
}

/// One of its files.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct RoleFile {
    pub path: String,
    pub sha256: String,
    pub content_base64: String,
    /// Written 0755 when set (a script a service runs), else 0644; unset
    /// from a core that does not say.
    #[serde(default)]
    pub executable: bool,
}

impl std::fmt::Debug for RoleFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RoleFile")
            .field("path", &self.path)
            .field("sha256", &self.sha256)
            .finish_non_exhaustive()
    }
}

/// What the node adds to every module of its role.
#[derive(Debug, Clone, Default)]
pub struct Local {
    /// The agent's directory: `ca.crt`, `machine.pem`, the copies' source.
    pub machine_dir: std::path::PathBuf,
    /// Where each module's copy goes, `<module>/` under it
    /// (`QD_MACHINE_DIR`).
    pub copies: std::path::PathBuf,
    /// The other machines the core lists, for `hosts.yml`.
    pub hosts: Vec<crate::role_hosts::Host>,
    /// The group owning this host's Docker socket (`QD_DOCKER_GID`).
    pub docker_gid: Option<u32>,
    /// The group owning this host's persistent journal (`QD_JOURNAL_GID`).
    pub journal_gid: Option<u32>,
    /// The data drives qd-join prepared (`QD_DRIVES`, `QD_DRIVES_DIR`).
    pub drives: Option<Drives>,
}

/// The machine's data drives: each a disk of its own, mounted as `1` to
/// `count` under `dir` by qd-join (the lake's).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drives {
    pub count: u16,
    pub dir: String,
    /// The lake's one disk is a DRBD peer, mounted as drive 1 only while
    /// this machine holds the lake (`QD_LAKE_DRBD=1`, core decision 0109).
    pub drbd: bool,
}

impl Drives {
    /// From `QD_DRIVES` (1 to 32) and `QD_DRIVES_DIR` (an absolute path) as
    /// `get` gives them; none when either is missing or out of form (said
    /// in the log).
    pub fn from(get: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let count = get("QD_DRIVES")
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())?;
        let dir = get("QD_DRIVES_DIR")
            .map(|v| v.trim().to_string())
            .unwrap_or_default();
        match count.parse::<u16>() {
            Ok(n) if (1..=32).contains(&n) && dir.starts_with('/') => Some(Self {
                count: n,
                dir,
                drbd: get("QD_LAKE_DRBD").is_some_and(|v| v.trim() == "1"),
            }),
            _ => {
                tracing::warn!(
                    "QD_DRIVES and QD_DRIVES_DIR are not 1 to 32 and an absolute path: no drives"
                );
                None
            }
        }
    }

    /// From qd-node's environment.
    pub fn from_env() -> Option<Self> {
        Self::from(|name| std::env::var(name).ok())
    }
}

/// Docker's socket on the host.
pub const DOCKER_SOCKET: &str = "/var/run/docker.sock";

/// The host's persistent journal.
pub const JOURNAL: &str = "/var/log/journal";

/// The group owning `socket`, if it can be read.
pub fn docker_gid(socket: &Path) -> Option<u32> {
    group_of(socket, "QD_DOCKER_GID")
}

/// The group owning `journal`, if it can be read.
pub fn journal_gid(journal: &Path) -> Option<u32> {
    group_of(journal, "QD_JOURNAL_GID")
}

fn group_of(path: &Path, variable: &str) -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    match std::fs::metadata(path) {
        Ok(m) => Some(m.gid()),
        Err(e) => {
            tracing::warn!("{}: {e}; {variable} is not written", path.display());
            None
        }
    }
}

/// Put every module's files under `root`; the first module whose files do
/// not check stops it, with its name and why.
pub fn place(root: &Path, modules: &[RoleModule], local: &Local) -> Result<(), String> {
    std::fs::create_dir_all(root).map_err(|e| format!("{}: {e}", root.display()))?;
    for m in modules {
        place_module(root, m, local).map_err(|e| format!("module {}: {e}", m.name))?;
    }
    Ok(())
}

fn place_module(root: &Path, m: &RoleModule, local: &Local) -> Result<(), String> {
    if !plain(&m.name) || m.name.contains('/') {
        return Err("not a module's name".into());
    }
    let next = root.join(format!("{}.new", m.name));
    let _ = std::fs::remove_dir_all(&next);
    let current = root.join(&m.name);
    let copy = local.copies.join(&m.name);
    let mut env = m.env.clone();
    env.insert("QD_MACHINE_DIR".into(), copy.display().to_string());
    env.insert(
        "QD_SECRETS_DIR".into(),
        current.join(SECRETS).display().to_string(),
    );
    if let Some(gid) = local.docker_gid {
        env.insert("QD_DOCKER_GID".into(), gid.to_string());
    }
    if let Some(gid) = local.journal_gid {
        env.insert("QD_JOURNAL_GID".into(), gid.to_string());
    }
    if let Some(drives) = &local.drives {
        env.insert("QD_DRIVES".into(), drives.count.to_string());
        env.insert("QD_DRIVES_DIR".into(), drives.dir.clone());
        if drives.drbd {
            env.insert("QD_LAKE_DRBD".into(), "1".into());
        }
    }
    let pools = env.remove(POOLS_ENV);
    let written = write_all(&next, &m.files)
        .and_then(|()| write_pools(&next, m, pools.as_deref()))
        .and_then(|()| write_env(&next, &env))
        .and_then(|()| write_secrets(&next, &m.secrets, m.uid))
        .and_then(|()| crate::role_hosts::write(&next, &m.services, &local.hosts));
    if let Err(e) = written {
        let _ = std::fs::remove_dir_all(&next);
        return Err(e);
    }
    let keep: &[&str] = if m.secrets.is_empty() && kept_secrets(&current, &m.name) {
        &[SECRETS]
    } else {
        &[]
    };
    let moved = move_into(&next, &current, keep);
    let _ = std::fs::remove_dir_all(&next);
    moved?;
    crate::machine_copies::copy(&local.machine_dir, &copy, m.uid)
        .map(|_| ())
        .map_err(|e| format!("its copy of the machine's certificate: {e}"))
}

/// The module's folder of secrets.
const SECRETS: &str = "secrets";

/// The lake's pools as the core hands them (core decision 0110): not in
/// the module's `.env` but in [`POOLS_FILE`], read by RustFS's start
/// script, so that a pool added or taken out changes neither the compose
/// project's values nor the folder's fingerprint
/// ([`crate::registry::fingerprint`]) and no running node is recreated:
/// RustFS 1.1.0 takes the new pools live (its pool hot reload, which the
/// core asks the lake's adapter for) and writes them into every node's
/// own copy; a node started later reads the file.
pub const POOLS_ENV: &str = "QD_LAKE_POOLS";
/// The file of [`POOLS_ENV`], in the module's folder (mounted as a folder,
/// so a file renamed in place is seen).
pub const POOLS_FILE: &str = "lake/pools";

/// Writes [`POOLS_FILE`] for a module running RustFS (empty without
/// pools), so that its folder always holds what its compose mounts.
fn write_pools(dir: &Path, m: &RoleModule, pools: Option<&str>) -> Result<(), String> {
    if pools.is_none() && !m.services.iter().any(|s| s == "rustfs") {
        return Ok(());
    }
    let text = pools.unwrap_or_default();
    if text.len() > 4096 || text.contains(['\0', '\n', '\r']) {
        return Err(format!("{POOLS_ENV}: a value it cannot write"));
    }
    let path = dir.join(POOLS_FILE);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{POOLS_FILE}: {e}"))?;
    }
    std::fs::write(&path, format!("{text}\n")).map_err(|e| format!("{POOLS_FILE}: {e}"))
}

/// Whether `current` holds secrets an answer without any leaves in place:
/// said at WARN, naming how many (never their values).
fn kept_secrets(current: &Path, module: &str) -> bool {
    let count = std::fs::read_dir(current.join(SECRETS))
        .map(|entries| entries.flatten().count())
        .unwrap_or(0);
    if count > 0 {
        tracing::warn!(
            %module,
            kept = count,
            "the core handed no secrets for this module: the ones on disk are kept \
             (the core holds them in memory only; the master's agent hands them again)"
        );
    }
    count > 0
}

/// `next`'s entries moved into `current`, which is kept (made when absent):
/// each file renamed over the one it replaces unless that one already has
/// its bytes, mode and owner; each folder kept and filled the same way;
/// whatever `next` has not removed, but the entries of `current` named in
/// `keep` (top level only). `next` is left with what was not moved.
fn move_into(next: &Path, current: &Path, keep: &[&str]) -> Result<(), String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let fail = |p: &Path, step: &'static str| {
        let p = p.display().to_string();
        move |e: std::io::Error| format!("{p} ({step}): {e}")
    };
    let wanted = std::fs::symlink_metadata(next).map_err(fail(next, "read"))?;
    match std::fs::symlink_metadata(current) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => {
            std::fs::remove_file(current).map_err(fail(current, "remove"))?;
            return std::fs::rename(next, current).map_err(fail(current, "rename into place"));
        }
        Err(_) => {
            return std::fs::rename(next, current).map_err(fail(current, "rename into place"))
        }
    }
    let mut names = std::collections::BTreeSet::new();
    for entry in std::fs::read_dir(next).map_err(fail(next, "list"))? {
        let entry = entry.map_err(fail(next, "list"))?;
        let name = entry.file_name();
        let (from, to) = (next.join(&name), current.join(&name));
        names.insert(name);
        let new = std::fs::symlink_metadata(&from).map_err(fail(&from, "read"))?;
        let old = std::fs::symlink_metadata(&to).ok();
        if new.is_dir() {
            if old.as_ref().is_some_and(|o| !o.is_dir()) {
                std::fs::remove_file(&to).map_err(fail(&to, "remove"))?;
            }
            move_into(&from, &to, &[])?;
            continue;
        }
        if let Some(old) = &old {
            if old.is_dir() {
                std::fs::remove_dir_all(&to).map_err(fail(&to, "remove"))?;
            } else if old.is_file()
                && old.mode() == new.mode()
                && old.uid() == new.uid()
                && old.gid() == new.gid()
                && std::fs::read(&to).ok() == std::fs::read(&from).ok()
            {
                continue;
            }
        }
        std::fs::rename(&from, &to).map_err(fail(&to, "rename into place"))?;
    }
    for entry in std::fs::read_dir(current).map_err(fail(current, "list"))? {
        let entry = entry.map_err(fail(current, "list"))?;
        let name = entry.file_name();
        if names.contains(&name) || keep.iter().any(|k| name == std::ffi::OsStr::new(k)) {
            continue;
        }
        let gone = entry.path();
        let removed = if entry.file_type().is_ok_and(|t| t.is_dir()) {
            std::fs::remove_dir_all(&gone)
        } else {
            std::fs::remove_file(&gone)
        };
        removed.map_err(fail(&gone, "remove"))?;
    }
    let mode = wanted.permissions().mode() & 0o7777;
    let had = std::fs::symlink_metadata(current).map_err(fail(current, "read"))?;
    if had.permissions().mode() & 0o7777 != mode {
        std::fs::set_permissions(current, std::fs::Permissions::from_mode(mode))
            .map_err(fail(current, "set its mode"))?;
    }
    if had.uid() != wanted.uid() || had.gid() != wanted.gid() {
        std::os::unix::fs::chown(current, Some(wanted.uid()), Some(wanted.gid()))
            .map_err(fail(current, "set its owner"))?;
    }
    Ok(())
}

fn write_all(dir: &Path, files: &[RoleFile]) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    for f in files {
        if !plain(&f.path) {
            return Err(format!("{}: a path outside the module", f.path));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&f.content_base64)
            .map_err(|_| format!("{}: not base64", f.path))?;
        let digest: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if digest != f.sha256 {
            return Err(format!("{}: its SHA-256 does not match", f.path));
        }
        let path = dir.join(&f.path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&path, bytes)
            .and_then(|()| {
                use std::os::unix::fs::PermissionsExt;
                let mode = if f.executable { 0o755 } else { 0o644 };
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))
            })
            .map_err(|e| format!("{}: {e}", f.path))?;
    }
    Ok(())
}

/// The `.env` of `env`, one `KEY='value'` per line: single-quoted, so
/// compose reads each value as it is. A name that is not a variable's, or
/// a value with a quote, a line break or a NUL, stops it.
fn write_env(dir: &Path, env: &BTreeMap<String, String>) -> Result<(), String> {
    let mut text = String::new();
    for (key, value) in env {
        let named = !key.is_empty()
            && key.len() <= 64
            && !key.starts_with(|c: char| c.is_ascii_digit())
            && key
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
        if !named {
            return Err(format!("{key:?}: not a variable's name"));
        }
        if value.len() > 4096 || value.contains(['\'', '\n', '\r', '\0']) {
            return Err(format!("{key}: a value it cannot write"));
        }
        text.push_str(&format!("{key}='{value}'\n"));
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(dir.join(".env"))
        .and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()))
        .map_err(|e| format!(".env: {e}"))
}

/// Each secret as `secrets/<name>`, owned by `uid` and only it reading it
/// (0400), in a folder only the agent opens (0700): Compose bind mounts each
/// file. A name that is not a file's stops it.
fn write_secrets(
    dir: &Path,
    secrets: &BTreeMap<String, SecretValue>,
    uid: u32,
) -> Result<(), String> {
    if secrets.is_empty() {
        return Ok(());
    }
    let folder = dir.join(SECRETS);
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
        .create(&folder)
        .map_err(|e| format!("secrets: {e}"))?;
    for (name, value) in secrets {
        if !plain(name) || name.contains('/') {
            return Err(format!("secret {name:?}: not a file's name"));
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = folder.join(name);
        let written = options
            .open(&file)
            .and_then(|mut f| std::io::Write::write_all(&mut f, value.0.as_bytes()));
        written.map_err(|e| format!("secret {name}: {e}"))?;
        crate::machine_copies::give(&file, uid)
            .and_then(|()| {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o400))
                    .map_err(|e| e.to_string())
            })
            .map_err(|e| format!("secret {name}: {e}"))?;
    }
    Ok(())
}

/// Relative, with plain segments only.
fn plain(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 255
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
}

#[cfg(test)]
mod tests;
