//! A role's named volumes, made for the uid its containers run as
//! (quality-sdk decision 0013, ruling C1): Docker makes a new volume owned
//! by root, and a container running as the module's uid cannot write a
//! path its image does not already hold (query-trino's `spill`). Before a
//! module's services start, each named volume its role's services mount is
//! made, when missing, with the labels Compose gives its own volumes, and
//! given to the uid when it is still empty:
//!
//! - **Only an empty volume is given.** A volume holding data keeps its
//!   owner, whatever it is: its files are the service's, not the agent's.
//!   An empty one owned by another uid is a new volume, or one its service
//!   never could write.
//! - **Generic.** The volumes are read from the module's own Compose files
//!   (`compose config`), never named here; external volumes and volumes of
//!   another driver, or with driver options, are left to Docker.
//! - **Root's module, nothing.** A role whose uid is 0 (root's) is left to
//!   Docker as before.
//!
//! `qd-node` runs as root on the host, so a volume's mount point is given
//! where Docker keeps it.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;

/// A named volume a role's service mounts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    /// Its key in the Compose file (`spill`).
    pub key: String,
    /// Docker's name for it (`query-trino_spill`).
    pub name: String,
}

/// What [`give`] did with a volume's mount point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Given {
    /// It was empty and owned by another uid: now the uid's.
    Given,
    /// Already the uid's.
    Already,
    /// It holds data and another owner: left as it is.
    Kept,
}

/// Docker, for a module's volumes.
#[async_trait]
pub trait Volumes: Send + Sync {
    /// The module's Compose configuration, as `compose config --format
    /// json` renders it from `<dir>/compose.yml` and `<dir>/hosts.yml`.
    async fn config(&self, module: &str, dir: &Path) -> Result<String, String>;
    /// The volume's mount point on the host; `None` when it does not exist.
    async fn mountpoint(&self, name: &str) -> Result<Option<PathBuf>, String>;
    /// Makes the volume as Compose would, labelled for `module`'s project
    /// and its `key`; its mount point.
    async fn create(&self, module: &str, volume: &Named) -> Result<PathBuf, String>;
}

/// Each named volume `services` mount in `config` (Compose's JSON), once,
/// in the order met; external ones and those of another driver or with
/// driver options are not.
pub fn declared(config: &str, services: &[String]) -> Result<Vec<Named>, String> {
    let v: serde_json::Value =
        serde_json::from_str(config).map_err(|_| "compose config does not read".to_string())?;
    let mut found: Vec<Named> = Vec::new();
    for service in services {
        let mounts = v["services"][service]["volumes"].as_array();
        for mount in mounts.into_iter().flatten() {
            if mount["type"] != "volume" {
                continue;
            }
            let Some(key) = mount["source"].as_str() else {
                continue; // an anonymous volume
            };
            let top = &v["volumes"][key];
            let driver = top["driver"].as_str().unwrap_or("local");
            let options = top["driver_opts"]
                .as_object()
                .is_some_and(|o| !o.is_empty());
            if top["external"] == true || driver != "local" || options {
                continue;
            }
            let name = top["name"].as_str().unwrap_or(key).to_string();
            if !found.iter().any(|n| n.name == name) {
                found.push(Named {
                    key: key.to_string(),
                    name,
                });
            }
        }
    }
    Ok(found)
}

/// `path` given to `uid` when it is an empty folder another owns; a folder
/// holding data keeps its owner.
pub fn give(path: &Path, uid: u32) -> Result<Given, String> {
    let what = |step: &str, e: std::io::Error| format!("{} ({step}): {e}", path.display());
    let owner = std::fs::metadata(path)
        .map_err(|e| what("read its owner", e))?
        .uid();
    if owner == uid {
        return Ok(Given::Already);
    }
    let empty = std::fs::read_dir(path)
        .map_err(|e| what("read it", e))?
        .next()
        .is_none();
    if !empty {
        return Ok(Given::Kept);
    }
    std::os::unix::fs::chown(path, Some(uid), None).map_err(|e| what("set its owner", e))?;
    Ok(Given::Given)
}

/// Each named volume of `module`'s `services` made when missing and, while
/// still empty, given to `uid`; nothing for root's uid.
pub async fn own(
    docker: &dyn Volumes,
    module: &str,
    dir: &Path,
    services: &[String],
    uid: u32,
) -> Result<(), String> {
    if uid == 0 {
        return Ok(());
    }
    let config = docker.config(module, dir).await?;
    for volume in declared(&config, services)? {
        let path = match docker.mountpoint(&volume.name).await? {
            Some(path) => path,
            None => docker.create(module, &volume).await?,
        };
        match give(&path, uid).map_err(|e| format!("volume {}: {e}", volume.key))? {
            Given::Given => tracing::info!(module, volume = %volume.key, uid, "volume given"),
            Given::Kept => {
                tracing::warn!(module, volume = %volume.key, uid, "volume holds data of another owner: kept")
            }
            Given::Already => {}
        }
    }
    Ok(())
}

/// The Docker CLI on the machine.
#[derive(Debug, Clone)]
pub struct VolumesCli {
    pub program: PathBuf,
}

impl VolumesCli {
    async fn output(&self, args: &[&str]) -> Result<std::process::Output, String> {
        let mut command = tokio::process::Command::new(&self.program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        tokio::time::timeout(Duration::from_secs(120), command.output())
            .await
            .map_err(|_| format!("docker {}: no exit in 120s", args[0]))?
            .map_err(|e| format!("docker {}: {e}", args[0]))
    }
}

#[async_trait]
impl Volumes for VolumesCli {
    async fn config(&self, module: &str, dir: &Path) -> Result<String, String> {
        let dir = dir.to_string_lossy().to_string();
        let (file, hosts) = (format!("{dir}/compose.yml"), format!("{dir}/hosts.yml"));
        let args = [
            "compose",
            "--project-name",
            module,
            "--project-directory",
            &dir,
            "--file",
            &file,
            "--file",
            &hosts,
            "config",
            "--format",
            "json",
        ];
        let out = self.output(&args).await?;
        if !out.status.success() {
            return Err("docker compose config failed".into());
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    async fn mountpoint(&self, name: &str) -> Result<Option<PathBuf>, String> {
        let args = ["volume", "inspect", "--format", "{{.Mountpoint}}", name];
        let out = self.output(&args).await?;
        if !out.status.success() {
            // `docker volume inspect` fails alike for a missing volume and
            // an unreachable daemon: `create` tells the second apart.
            return Ok(None);
        }
        Ok(Some(PathBuf::from(
            String::from_utf8_lossy(&out.stdout).trim(),
        )))
    }

    async fn create(&self, module: &str, volume: &Named) -> Result<PathBuf, String> {
        let project = format!("com.docker.compose.project={module}");
        let key = format!("com.docker.compose.volume={}", volume.key);
        let args = [
            "volume",
            "create",
            "--label",
            &project,
            "--label",
            &key,
            &volume.name,
        ];
        let out = self.output(&args).await?;
        if !out.status.success() {
            return Err(format!("docker volume create {} failed", volume.key));
        }
        self.mountpoint(&volume.name)
            .await?
            .ok_or_else(|| format!("volume {} made but not found", volume.key))
    }
}

#[cfg(test)]
mod tests;
