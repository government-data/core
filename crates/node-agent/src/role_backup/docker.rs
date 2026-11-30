//! The real [`Project`] and [`Disk`]: the Docker CLI on the machine, the
//! module's project as the registry round placed it (`<modules>/<module>/`,
//! `compose.yml` then `hosts.yml`), and the host's filesystems. `qd-node`
//! runs as root on the host, so a mount's source is read where Docker
//! keeps it.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;

use super::{Disk, Mount, Project};

/// A module's Compose project under `modules`.
#[derive(Debug, Clone)]
pub struct ComposeProject {
    pub program: PathBuf,
    /// `<QD_AGENT_DIR>/modules`.
    pub modules: PathBuf,
    /// The longest a `cp` may take; other calls take 10 minutes at most.
    pub copy_timeout: Duration,
}

impl ComposeProject {
    pub fn new(modules: PathBuf) -> Self {
        Self {
            program: PathBuf::from("docker"),
            modules,
            copy_timeout: Duration::from_secs(2 * 3600),
        }
    }

    fn compose(&self, module: &str, args: &[&str]) -> tokio::process::Command {
        let dir = self.modules.join(module);
        let mut command = tokio::process::Command::new(&self.program);
        command
            .arg("compose")
            .args(["--project-name", module, "--project-directory"])
            .arg(&dir)
            .arg("--file")
            .arg(dir.join("compose.yml"));
        if dir.join("hosts.yml").is_file() {
            command.arg("--file").arg(dir.join("hosts.yml"));
        }
        command.args(args).stdin(Stdio::null()).kill_on_drop(true);
        command
    }

    async fn output(&self, mut command: tokio::process::Command) -> Result<String, String> {
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let out = tokio::time::timeout(Duration::from_secs(600), command.output())
            .await
            .map_err(|_| "no exit in 600s".to_string())?
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(last_line(&out.stderr))
        }
    }

    async fn status(&self, mut command: tokio::process::Command) -> Result<(), String> {
        command.stderr(Stdio::piped());
        let child = command.spawn().map_err(|e| e.to_string())?;
        let out = tokio::time::timeout(self.copy_timeout, child.wait_with_output())
            .await
            .map_err(|_| format!("no exit in {}s", self.copy_timeout.as_secs()))?
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(last_line(&out.stderr))
        }
    }
}

/// Docker's last line of complaint, briefly.
fn last_line(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let line = text.lines().rev().find(|l| !l.trim().is_empty());
    let line: String = line.unwrap_or("failed").chars().take(200).collect();
    line.trim().to_string()
}

#[async_trait]
impl Project for ComposeProject {
    async fn running(&self, module: &str) -> Result<Vec<String>, String> {
        let out = self
            .output(self.compose(module, &["ps", "--services", "--status", "running"]))
            .await?;
        Ok(out
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect())
    }

    async fn stop(&self, module: &str, services: &[String]) -> Result<(), String> {
        if services.is_empty() {
            return Ok(());
        }
        let mut command = self.compose(module, &["stop"]);
        command.args(services);
        self.output(command).await.map(|_| ())
    }

    async fn start(&self, module: &str, services: &[String]) -> Result<(), String> {
        if services.is_empty() {
            return Ok(());
        }
        let mut command = self.compose(module, &["start"]);
        command.args(services);
        self.output(command).await.map(|_| ())
    }

    async fn copy_out(
        &self,
        module: &str,
        service: &str,
        path: &str,
        file: &Path,
    ) -> Result<(), String> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let out = options.open(file).map_err(|e| e.kind().to_string())?;
        let source = format!("{service}:{path}");
        let mut command = self.compose(module, &["cp", &source, "-"]);
        command.stdout(out);
        self.status(command).await
    }

    async fn copy_in(
        &self,
        module: &str,
        service: &str,
        target: &str,
        file: &Path,
    ) -> Result<(), String> {
        let input = std::fs::File::open(file).map_err(|e| e.kind().to_string())?;
        let target = format!("{service}:{target}");
        let mut command = self.compose(module, &["cp", "-", &target]);
        command.stdin(input).stdout(Stdio::null());
        self.status(command).await
    }

    async fn mounts(&self, module: &str, service: &str) -> Result<Vec<Mount>, String> {
        let ids = self
            .output(self.compose(module, &["ps", "--all", "--quiet", service]))
            .await?;
        let id = ids
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .ok_or_else(|| format!("{service} has no container"))?;
        let mut inspect = tokio::process::Command::new(&self.program);
        inspect.args(["inspect", id]).stdin(Stdio::null());
        mounts_of(&self.output(inspect).await?)
    }
}

/// The mounts in `docker inspect`'s answer.
pub fn mounts_of(inspect: &str) -> Result<Vec<Mount>, String> {
    let v: serde_json::Value =
        serde_json::from_str(inspect).map_err(|_| "docker inspect does not read".to_string())?;
    let all = v[0]["Mounts"]
        .as_array()
        .ok_or("docker inspect names no container")?;
    Ok(all
        .iter()
        .filter_map(|m| {
            Some(Mount {
                destination: m["Destination"].as_str()?.to_string(),
                source: PathBuf::from(m["Source"].as_str()?),
            })
        })
        .collect())
}

/// The host's filesystems.
#[derive(Debug, Clone, Copy, Default)]
pub struct HostDisk;

impl Disk for HostDisk {
    fn free(&self, dir: &Path) -> Result<u64, String> {
        let s = rustix::fs::statvfs(dir).map_err(|e| format!("free space: {e}"))?;
        Ok(s.f_bavail.saturating_mul(s.f_frsize))
    }

    fn used(&self, sources: &[PathBuf]) -> Result<u64, String> {
        let mut total = 0u64;
        for source in sources {
            total = total.saturating_add(size(source).map_err(|e| format!("size: {}", e.kind()))?);
        }
        Ok(total)
    }
}

/// The bytes of the files under `path`, symbolic links not followed.
fn size(path: &Path) -> std::io::Result<u64> {
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.is_dir() {
        return Ok(meta.len());
    }
    let mut total = 0u64;
    for entry in std::fs::read_dir(path)? {
        total = total.saturating_add(size(&entry?.path())?);
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    #[test]
    fn the_mounts_come_from_docker_inspect() {
        let inspect = r#"[{"Mounts": [
            {"Type": "volume", "Source": "/var/lib/docker/volumes/v/_data", "Destination": "/data"},
            {"Type": "bind", "Source": "/srv/disk1", "Destination": "/data/1"}]}]"#;
        let mounts = mounts_of(inspect).unwrap();
        assert_eq!(mounts.len(), 2);
        assert_eq!(mounts[1].source, PathBuf::from("/srv/disk1"));
        assert!(mounts_of("[]").is_err());
        assert!(mounts_of("nope").is_err());
    }

    #[test]
    fn the_disk_sums_files_and_tells_free_space() {
        let dir = TempDir::new();
        std::fs::create_dir_all(dir.path().join("a/b")).unwrap();
        std::fs::write(dir.path().join("a/one"), [0u8; 100]).unwrap();
        std::fs::write(dir.path().join("a/b/two"), [0u8; 50]).unwrap();
        std::os::unix::fs::symlink("/", dir.path().join("a/root")).unwrap();
        let used = HostDisk.used(&[dir.path().join("a")]).unwrap();
        assert!((150..200).contains(&used), "{used}");
        assert!(HostDisk.free(dir.path()).unwrap() > 0);
        assert!(HostDisk.used(&[dir.path().join("missing")]).is_err());
    }
}
