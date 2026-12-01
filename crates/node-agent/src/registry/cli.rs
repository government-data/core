//! The Docker CLI as processes: [`super::Docker`] on the machine.

use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;

use super::{Docker, RegistryGrant};

/// The Docker CLI as processes; `program` is `docker`.
#[derive(Debug, Clone)]
pub struct DockerCli {
    pub program: PathBuf,
    pub timeout: Duration,
}

impl Default for DockerCli {
    fn default() -> Self {
        Self {
            program: PathBuf::from("docker"),
            timeout: Duration::from_secs(15 * 60),
        }
    }
}

#[async_trait]
impl Docker for DockerCli {
    async fn login(&self, config: &Path, grant: &RegistryGrant) -> Result<(), String> {
        let args = [
            "login",
            "--username",
            grant.username.as_str(),
            "--password-stdin",
            grant.host.as_str(),
        ];
        self.run(config, &args, Some(grant.password.clone())).await
    }

    async fn pull(&self, config: &Path, image: &str) -> Result<(), String> {
        self.run(config, &["pull", "--quiet", image], None).await
    }

    async fn up(
        &self,
        config: &Path,
        module: &str,
        dir: &Path,
        services: &[String],
    ) -> Result<(), String> {
        let dir = dir.to_string_lossy().to_string();
        let file = format!("{dir}/compose.yml");
        let hosts = format!("{dir}/hosts.yml");
        let mut args = vec![
            "compose",
            "--project-name",
            module,
            "--project-directory",
            dir.as_str(),
            "--file",
            file.as_str(),
            "--file",
            hosts.as_str(),
            "up",
            "--detach",
            "--no-build",
        ];
        args.extend(services.iter().map(String::as_str));
        self.run(config, &args, None).await
    }

    async fn own_volumes(
        &self,
        module: &str,
        dir: &Path,
        services: &[String],
        uid: u32,
    ) -> Result<(), String> {
        let volumes = crate::role_volumes::VolumesCli {
            program: self.program.clone(),
        };
        crate::role_volumes::own(&volumes, module, dir, services, uid).await
    }

    async fn down(&self, config: &Path, module: &str, dir: &Path) -> Result<(), String> {
        let dir = dir.to_string_lossy().to_string();
        let file = format!("{dir}/compose.yml");
        let hosts = format!("{dir}/hosts.yml");
        let args = [
            "compose",
            "--project-name",
            module,
            "--project-directory",
            dir.as_str(),
            "--file",
            file.as_str(),
            "--file",
            hosts.as_str(),
            "down",
            "--remove-orphans",
        ];
        self.run(config, &args, None).await
    }
}

impl DockerCli {
    /// Runs `docker --config <config> <args>` with `input` on its standard
    /// input; its output is not kept (a login's could echo the user).
    async fn run(&self, config: &Path, args: &[&str], input: Option<String>) -> Result<(), String> {
        use std::process::{Command, Stdio};
        let mut command = Command::new(&self.program);
        command
            .arg("--config")
            .arg(config)
            .args(args)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let what = args.first().copied().unwrap_or_default().to_string();
        let run = tokio::task::spawn_blocking(move || -> Result<bool, String> {
            let mut child = command.spawn().map_err(|e| e.to_string())?;
            if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
                std::io::Write::write_all(&mut stdin, input.as_bytes())
                    .map_err(|e| e.to_string())?;
            }
            Ok(child.wait().map_err(|e| e.to_string())?.success())
        });
        match tokio::time::timeout(self.timeout, run).await {
            Ok(Ok(Ok(true))) => Ok(()),
            Ok(Ok(Ok(false))) => Err(format!("docker {what} failed")),
            Ok(Ok(Err(e))) => Err(format!("docker {what}: {e}")),
            Ok(Err(e)) => Err(format!("docker {what}: {e}")),
            Err(_) => Err(format!(
                "docker {what}: no exit in {}s",
                self.timeout.as_secs()
            )),
        }
    }
}
