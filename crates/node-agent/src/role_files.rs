//! The files of each module a machine's role runs (quality-sdk decision
//! 0013, contract e), as the core hands them with the registry token: put
//! under `<root>/<module>/`, each checked against its SHA-256 first. A
//! module's files are written into `<module>.new` and renamed over the
//! folder before it only once every file checked, so a bad answer leaves
//! the files in use as they were. The role's `env` (its `IMAGE_*` values,
//! not secret) becomes the module's `.env`, which compose reads from the
//! project directory (0013, contract d). The role's secrets go to
//! `secrets/<name>`, 0600, beside it (0013; ruling 96): a module's compose
//! file reads them from `./secrets`. A value is never logged or printed.
//!
//! The node's own values join the role's (ruling R3 of 2026-11-29):
//! `QD_MACHINE_DIR` (the agent's directory: `ca.crt`, `machine.pem`) and
//! `QD_SECRETS_DIR` (the module's `secrets/`); the `.env` is 0600, as a lake
//! role's root keys are in it. Beside it, `hosts.yml` ([`crate::role_hosts`]).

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
    /// The agent's directory (`QD_MACHINE_DIR`).
    pub machine_dir: std::path::PathBuf,
    /// The other machines the core lists, for `hosts.yml`.
    pub hosts: Vec<crate::role_hosts::Host>,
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
    let mut env = m.env.clone();
    env.insert(
        "QD_MACHINE_DIR".into(),
        local.machine_dir.display().to_string(),
    );
    env.insert(
        "QD_SECRETS_DIR".into(),
        current.join("secrets").display().to_string(),
    );
    let written = write_all(&next, &m.files)
        .and_then(|()| write_env(&next, &env))
        .and_then(|()| write_secrets(&next, &m.secrets))
        .and_then(|()| crate::role_hosts::write(&next, &m.services, &local.hosts));
    if let Err(e) = written {
        let _ = std::fs::remove_dir_all(&next);
        return Err(e);
    }
    let _ = std::fs::remove_dir_all(&current);
    std::fs::rename(&next, &current).map_err(|e| e.to_string())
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
        std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", f.path))?;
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

/// Each secret as `secrets/<name>`, only its owner reading it (0600), in
/// a folder only it opens (0700). A name that is not a file's stops it.
fn write_secrets(dir: &Path, secrets: &BTreeMap<String, SecretValue>) -> Result<(), String> {
    if secrets.is_empty() {
        return Ok(());
    }
    let folder = dir.join("secrets");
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
        let written = options
            .open(folder.join(name))
            .and_then(|mut f| std::io::Write::write_all(&mut f, value.0.as_bytes()));
        written.map_err(|e| format!("secret {name}: {e}"))?;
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
mod tests {
    use super::*;
    use crate::testing::TempDir;

    fn file(path: &str, bytes: &[u8]) -> RoleFile {
        RoleFile {
            path: path.into(),
            sha256: Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
            content_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
        }
    }

    fn module(name: &str, files: Vec<RoleFile>) -> RoleModule {
        RoleModule {
            name: name.into(),
            version: "0.2.1".into(),
            services: vec!["rustfs".into()],
            files,
            env: BTreeMap::new(),
            secrets: BTreeMap::new(),
        }
    }

    fn local(_dir: &Path) -> Local {
        Local {
            machine_dir: "/var/lib/qd-node".into(),
            hosts: vec![crate::role_hosts::Host {
                names: vec!["qd-master".into()],
                address: "10.0.0.10".into(),
            }],
        }
    }

    #[test]
    fn each_modules_files_go_under_its_folder() {
        let dir = TempDir::new();
        let m = module(
            "lake-rustfs",
            vec![
                file("compose.yml", b"services: {}\n"),
                file("compose/gate.sh", b"#!/bin/sh\n"),
            ],
        );
        place(dir.path(), &[m], &Local::default()).unwrap();
        let read =
            |p: &str| std::fs::read_to_string(dir.path().join("lake-rustfs").join(p)).unwrap();
        assert_eq!(read("compose.yml"), "services: {}\n");
        assert_eq!(read("compose/gate.sh"), "#!/bin/sh\n");
    }

    #[test]
    fn a_file_that_does_not_check_leaves_the_files_in_use() {
        let dir = TempDir::new();
        place(
            dir.path(),
            &[module(
                "lake-rustfs",
                vec![file("compose.yml", b"services: {}\n")],
            )],
            &Local::default(),
        )
        .unwrap();
        let mut wrong = file("compose.yml", b"v2");
        wrong.sha256 = "0".repeat(64);
        for bad in [
            vec![wrong],
            vec![file("../escape.sh", b"x")],
            vec![file("/etc/passwd", b"x")],
        ] {
            assert!(place(dir.path(), &[module("lake-rustfs", bad)], &Local::default()).is_err());
        }
        let kept = std::fs::read_to_string(dir.path().join("lake-rustfs/compose.yml")).unwrap();
        assert_eq!(kept, "services: {}\n");
        assert!(!dir.path().join("lake-rustfs.new").exists());
        assert!(!dir.path().join("escape.sh").exists());
        assert!(place(dir.path(), &[module("../x", vec![])], &Local::default()).is_err());
    }

    #[test]
    fn the_roles_env_is_the_modules_env_file() {
        let dir = TempDir::new();
        let compose = b"services:\n  rustfs: { image: r }\n";
        let mut m = module("lake-rustfs", vec![file("compose.yml", compose)]);
        m.env
            .insert("IMAGE_GATE".into(), "r.example/gate@sha256:ab".into());
        m.env.insert("QD_CORE_NAME".into(), "app-1".into());
        place(dir.path(), &[m.clone()], &local(dir.path())).unwrap();
        let env = std::fs::read_to_string(dir.path().join("lake-rustfs/.env")).unwrap();
        let secrets = dir.path().join("lake-rustfs/secrets");
        assert_eq!(
            env,
            format!(
                "IMAGE_GATE='r.example/gate@sha256:ab'\nQD_CORE_NAME='app-1'\n\
                 QD_MACHINE_DIR='/var/lib/qd-node'\nQD_SECRETS_DIR='{}'\n",
                secrets.display()
            )
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let env_file = dir.path().join("lake-rustfs/.env");
            let mode = std::fs::metadata(env_file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let hosts = std::fs::read_to_string(dir.path().join("lake-rustfs/hosts.yml")).unwrap();
        assert!(hosts.contains("- \"qd-master:10.0.0.10\""), "{hosts}");
        for (key, value) in [
            ("lower", "x"),
            ("1ST", "x"),
            ("A B", "x"),
            ("QUOTED", "it's"),
            ("LINES", "a\nB=c"),
        ] {
            let mut bad = m.clone();
            bad.env.insert(key.into(), value.into());
            assert!(
                place(dir.path(), &[bad], &Local::default()).is_err(),
                "{key}"
            );
        }
        let kept = std::fs::read_to_string(dir.path().join("lake-rustfs/.env")).unwrap();
        assert_eq!(kept, env);
    }

    #[test]
    fn the_roles_secrets_are_files_only_the_agent_reads() {
        let dir = TempDir::new();
        let mut m = module("query-trino", vec![file("compose.yml", b"services: {}\n")]);
        m.secrets.insert(
            "trino-shared-secret".into(),
            SecretValue("invented-value".into()),
        );
        place(dir.path(), &[m.clone()], &local(dir.path())).unwrap();
        let path = dir.path().join("query-trino/secrets/trino-shared-secret");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "invented-value");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&path), 0o600);
            assert_eq!(mode(path.parent().unwrap()), 0o700);
        }
        assert!(!format!("{m:?}").contains("invented-value"));
        let mut bad = m.clone();
        bad.secrets
            .insert("../x".into(), SecretValue("invented-value".into()));
        assert!(place(dir.path(), &[bad], &Local::default()).is_err());
        assert!(path.exists(), "the files in use are kept");
    }
}
