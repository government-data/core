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

    async fn has_image(&self, config: &Path, image: &str) -> bool {
        self.run(
            config,
            &["image", "inspect", "--format", "{{.Id}}", image],
            None,
        )
        .await
        .is_ok()
    }

    async fn up(
        &self,
        config: &Path,
        module: &str,
        dir: &Path,
        services: &[String],
    ) -> Result<(), String> {
        self.up_with(config, module, dir, services, false).await
    }

    async fn recreate(
        &self,
        config: &Path,
        module: &str,
        dir: &Path,
        services: &[String],
    ) -> Result<(), String> {
        self.up_with(config, module, dir, services, true).await
    }

    async fn states(
        &self,
        module: &str,
        dir: &Path,
        services: &[String],
    ) -> Result<Vec<crate::rollout::Container>, String> {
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
        ];
        if Path::new(&hosts).is_file() {
            args.extend(["--file", hosts.as_str()]);
        }
        args.extend(["ps", "--all", "--format", "json"]);
        args.extend(services.iter().map(String::as_str));
        let out = self.output(&args).await?;
        crate::rollout::containers(&out)
    }

    async fn logs(&self, container: &str) -> Result<String, String> {
        let program = self.program.to_string_lossy().to_string();
        let mut command = tokio::process::Command::new("sh");
        command
            .args([
                "-c",
                r#"exec "$0" logs --tail "$1" "$2" 2>&1"#,
                program.as_str(),
                &crate::rollout::TAIL_LINES.to_string(),
                container,
            ])
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        let out = tokio::time::timeout(Duration::from_secs(30), command.output())
            .await
            .map_err(|_| "docker logs: no exit in 30s".to_string())?
            .map_err(|e| format!("docker logs: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err("docker logs failed".into())
        }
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

    async fn hosts_files(&self, module: &str) -> Result<Vec<(String, PathBuf)>, String> {
        let project = format!("label=com.docker.compose.project={module}");
        let ps = self
            .output(&[
                "ps",
                "--filter",
                project.as_str(),
                "--format",
                "{{.ID}}\t{{.Label \"com.docker.compose.service\"}}",
            ])
            .await?;
        let running: Vec<(String, String)> = ps
            .lines()
            .filter_map(|l| l.trim().split_once('\t'))
            .filter(|(id, _)| !id.is_empty())
            .map(|(id, s)| (id.to_string(), s.to_string()))
            .collect();
        if running.is_empty() {
            return Ok(Vec::new());
        }
        let mut args = vec!["inspect", "--format", "{{.Id}}\t{{.HostsPath}}"];
        args.extend(running.iter().map(|(id, _)| id.as_str()));
        let out = self.output(&args).await?;
        Ok(out
            .lines()
            .filter_map(|l| l.trim().split_once('\t'))
            .filter(|(_, path)| !path.is_empty())
            .filter_map(|(id, path)| {
                running
                    .iter()
                    .find(|(short, _)| id.starts_with(short.as_str()))
                    .map(|(_, service)| (service.clone(), PathBuf::from(path)))
            })
            .collect())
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

/// How long `up --wait` waits for a role's healthchecks.
pub(super) const WAIT_SECS: &str = "240";

impl DockerCli {
    async fn up_with(
        &self,
        config: &Path,
        module: &str,
        dir: &Path,
        services: &[String],
        recreate: bool,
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
            "--wait",
            "--wait-timeout",
            WAIT_SECS,
        ];
        args.push(if recreate {
            "--force-recreate"
        } else {
            "--no-recreate"
        });
        args.extend(services.iter().map(String::as_str));
        self.run(config, &args, None).await
    }

    /// `docker <args>`'s standard output (no registry configuration); a
    /// failure names the last line Docker wrote on its standard error,
    /// masked.
    async fn output(&self, args: &[&str]) -> Result<String, String> {
        let mut command = tokio::process::Command::new(&self.program);
        command
            .args(args)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        let what = command_of(args);
        let out = tokio::time::timeout(Duration::from_secs(60), command.output())
            .await
            .map_err(|_| format!("docker {what}: no exit in 60s"))?
            .map_err(|e| format!("docker {what}: {e}"))?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        let said = said(&out.stderr, LAST_LINE_BYTES);
        Err(if said.is_empty() {
            format!("docker {what} failed")
        } else {
            format!("docker {what} failed: {said}")
        })
    }

    /// Runs `docker --config <config> <args>` with `input` on its standard
    /// input. Its standard output is not kept (a login's could echo the
    /// user); its standard error is: on a failure its last lines, masked
    /// ([`logging::redact_text`]) and within [`STDERR_TAIL_BYTES`], are
    /// logged at WARN with the module and the command, and follow the
    /// error's first line (`docker compose up failed (exit 1)`), so the
    /// role's report carries them ([`crate::rollout`]).
    async fn run(&self, config: &Path, args: &[&str], input: Option<String>) -> Result<(), String> {
        use std::process::Stdio;
        let mut command = tokio::process::Command::new(&self.program);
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
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let what = command_of(args);
        let module = module_of(args);
        let run = async move {
            let mut child = command.spawn().map_err(|e| e.to_string())?;
            if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
                tokio::io::AsyncWriteExt::write_all(&mut stdin, input.as_bytes())
                    .await
                    .map_err(|e| e.to_string())?;
            }
            child.wait_with_output().await.map_err(|e| e.to_string())
        };
        let out = match tokio::time::timeout(self.timeout, run).await {
            Ok(Ok(out)) => out,
            Ok(Err(e)) => return Err(format!("docker {what}: {e}")),
            Err(_) => {
                let secs = self.timeout.as_secs();
                tracing::warn!(module = %module, command = %what, "docker gave no exit in {secs}s: stopped");
                return Err(format!("docker {what}: no exit in {secs}s"));
            }
        };
        if out.status.success() {
            return Ok(());
        }
        let exit = out
            .status
            .code()
            .map_or_else(|| "a signal".to_string(), |c| c.to_string());
        let stderr = said(&out.stderr, STDERR_TAIL_BYTES);
        tracing::warn!(
            module = %module,
            command = %what,
            exit = %exit,
            stderr = %stderr,
            "docker failed"
        );
        let head = format!("docker {what} failed (exit {exit})");
        Err(if stderr.is_empty() {
            head
        } else {
            format!("{head}\n{stderr}")
        })
    }
}

/// The most bytes of Docker's standard error kept from a failed command
/// (its last lines).
pub(super) const STDERR_TAIL_BYTES: usize = 1536;
/// The most bytes of the one line a failed `compose ps` names.
const LAST_LINE_BYTES: usize = 300;
/// The most bytes of Docker's standard error read for those (its end).
const STDERR_READ_BYTES: usize = 64 * 1024;

/// The last lines of `stderr` within `max` bytes, masked: credentials,
/// tokens and addresses never reach a log or the core.
pub(super) fn said(stderr: &[u8], max: usize) -> String {
    let from = stderr.len().saturating_sub(STDERR_READ_BYTES);
    let text = String::from_utf8_lossy(&stderr[from..]);
    logging::last_lines(&logging::redact_text(&text), max)
}

/// The command `args` run, for the log: `compose up --force-recreate`,
/// `compose down`, `pull`, `login`…
fn command_of(args: &[&str]) -> String {
    let Some(first) = args.first() else {
        return String::new();
    };
    if *first != "compose" {
        return (*first).to_string();
    }
    let verb = args
        .iter()
        .find(|a| matches!(**a, "up" | "down" | "ps" | "pull" | "config"))
        .copied()
        .unwrap_or("?");
    if verb == "up" && args.contains(&"--force-recreate") {
        "compose up --force-recreate".into()
    } else {
        format!("compose {verb}")
    }
}

/// The module a `compose` command is for (its project's name), or the
/// image a `pull` fetches; empty for any other.
fn module_of(args: &[&str]) -> String {
    match args.first().copied() {
        Some("compose") => args
            .iter()
            .position(|a| *a == "--project-name")
            .and_then(|i| args.get(i + 1))
            .map(|m| (*m).to_string())
            .unwrap_or_default(),
        Some("pull") => args.last().map(|i| (*i).to_string()).unwrap_or_default(),
        _ => String::new(),
    }
}
