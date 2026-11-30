//! A cluster's machine pulls its role's images with the registry token the
//! core hands out (quality-sdk decision 0013): it asks `GET
//! /internal/machines/registry` with its certificate ([`RegistryGate`]); on
//! an answer it logs in with a fresh configuration directory of its own
//! (0700, inside the agent's directory), pulls each image by digest, and
//! removes the directory whatever happens ([`pull_role`]). The password is
//! never logged nor written anywhere but that directory, for as long as
//! the pull lasts.

use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;

use crate::api::CallError;
use crate::cert::Credentials;
use crate::restart::identity;
use crate::store::FileStore;

/// How often a machine asks when it got an answer, or its role has none.
pub const ASK_EVERY: Duration = Duration::from_secs(6 * 3600);
/// How soon it asks again when the core holds no token, or did not answer.
pub const RETRY_AFTER: Duration = Duration::from_secs(10 * 60);
/// How soon it looks again while its first certificate is not in place
/// yet: joining writes it a moment after the agent starts.
pub const CERTIFICATE_WAIT: Duration = Duration::from_secs(5);
/// How soon it asks again while the machine waits for a person's approval:
/// its role's services start within this long of it.
pub const PENDING_RETRY: Duration = Duration::from_secs(60);
/// The 403's `reason` for a machine not approved yet.
const PENDING: &str = "pending";

/// The core's answer: the token and the role's images.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct RegistryGrant {
    pub host: String,
    pub username: String,
    pub password: String,
    pub expires_at: String,
    pub images: Vec<String>,
    /// Each module that declares the role, with its services and files.
    #[serde(default)]
    pub modules: Vec<crate::role_files::RoleModule>,
    /// Every other live machine with a known address (`hosts.yml`).
    #[serde(default)]
    pub machines: Vec<crate::role_hosts::Host>,
}

impl std::fmt::Debug for RegistryGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegistryGrant")
            .field("host", &self.host)
            .field("expires_at", &self.expires_at)
            .field("images", &self.images)
            .finish_non_exhaustive()
    }
}

/// Why the core handed no token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoGrant {
    /// 403 with `reason: pending`: the machine waits for a person.
    Pending,
    /// Any other failure, as [`crate::api::classify`] tells it.
    Call(CallError),
}

impl From<CallError> for NoGrant {
    fn from(e: CallError) -> Self {
        Self::Call(e)
    }
}

/// The route's answer: the grant for a success status, [`NoGrant::Pending`]
/// for a 403 whose body's `reason` is `pending`, else what the status means.
pub fn grant_from(
    status: u16,
    retry_after: Option<u64>,
    body: &[u8],
) -> Result<RegistryGrant, NoGrant> {
    #[derive(Deserialize)]
    struct Refusal {
        reason: Option<String>,
    }
    if (200..300).contains(&status) {
        return serde_json::from_slice(body).map_err(|_| CallError::Unavailable(status).into());
    }
    let reason = serde_json::from_slice::<Refusal>(body)
        .ok()
        .and_then(|r| r.reason);
    if status == 403 && reason.as_deref() == Some(PENDING) {
        return Err(NoGrant::Pending);
    }
    Err(crate::api::classify(status, retry_after).into())
}

/// `GET /internal/machines/registry`, presenting the machine's certificate.
#[async_trait]
pub trait RegistryGate: Send + Sync {
    async fn registry(&self, identity: &Credentials, ca: &str) -> Result<RegistryGrant, NoGrant>;
}

/// The Docker CLI with a configuration directory of the caller's.
#[async_trait]
pub trait Docker: Send + Sync {
    /// `docker --config <config> login --username <user> --password-stdin
    /// <host>`, the password on its input.
    async fn login(&self, config: &Path, grant: &RegistryGrant) -> Result<(), String>;
    /// `docker --config <config> pull <image>`.
    async fn pull(&self, config: &Path, image: &str) -> Result<(), String>;
    /// `docker --config <config> compose --project-name <module>
    /// --project-directory <dir> --file <dir>/compose.yml --file
    /// <dir>/hosts.yml up --detach --no-build <services>`: the role's
    /// services of a module, resolving the other machines' names.
    async fn up(
        &self,
        config: &Path,
        module: &str,
        dir: &Path,
        services: &[String],
    ) -> Result<(), String>;
    /// `docker --config <config> compose --project-name <module>
    /// --project-directory <dir> --file <dir>/compose.yml --file
    /// <dir>/hosts.yml down --remove-orphans`: a module no longer handed
    /// stops; its volumes stay.
    async fn down(&self, config: &Path, module: &str, dir: &Path) -> Result<(), String>;
}

/// How a round ended, and so when to ask again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pulled {
    /// Every image pulled.
    All(usize),
    /// No installed module declares the machine's role, or its certificate
    /// is refused (403): nothing to pull.
    NotForRole,
    /// The machine's certificate is not in place yet: it is looked for
    /// again in seconds.
    NoCertificate(String),
    /// The machine waits for a person's approval: asked again in a minute.
    Pending,
    /// The core holds no token (503), did not answer, or a pull failed.
    Retry(String),
}

impl Pulled {
    /// When to ask again.
    pub fn next_in(&self) -> Duration {
        match self {
            Self::All(_) | Self::NotForRole => ASK_EVERY,
            Self::Retry(_) => RETRY_AFTER,
            Self::NoCertificate(_) => CERTIFICATE_WAIT,
            Self::Pending => PENDING_RETRY,
        }
    }
}

/// Ask the core and, with an answer, put each module's files under
/// `<QD_AGENT_DIR>/modules/` and pull the role's images.
pub async fn pull_role(store: &FileStore, gate: &dyn RegistryGate, docker: &dyn Docker) -> Pulled {
    let (identity, ca) = match identity(store) {
        Ok(found) => found,
        Err(e) => {
            let missing = matches!(store.current(), Ok(None)) || matches!(store.ca(), Ok(None));
            return if missing {
                Pulled::NoCertificate(e)
            } else {
                Pulled::Retry(format!("the certificate: {e}"))
            };
        }
    };
    let grant = match gate.registry(&identity, &ca).await {
        Ok(grant) => grant,
        Err(NoGrant::Pending) => return Pulled::Pending,
        Err(NoGrant::Call(CallError::Rejected(403) | CallError::Refused)) => {
            return Pulled::NotForRole
        }
        Err(NoGrant::Call(e)) => return Pulled::Retry(format!("registry: {e}")),
    };
    let local = crate::role_files::Local {
        machine_dir: store.dir().to_path_buf(),
        copies: store.path(crate::machine_copies::DIR),
        hosts: grant.machines.clone(),
        docker_gid: crate::role_files::docker_gid(Path::new(crate::role_files::DOCKER_SOCKET)),
    };
    if let Err(e) = crate::role_files::place(&store.path("modules"), &grant.modules, &local) {
        return Pulled::Retry(format!("the role's files: {e}"));
    }
    let config = store.path(&format!("docker-config-{}", std::process::id()));
    let modules = store.path("modules");
    let pulled = pull_with(&config, &grant, docker, &modules).await;
    if let Err(e) = remove(&config) {
        tracing::error!("the registry's configuration directory could not be removed: {e}");
    }
    match pulled {
        Ok(()) => Pulled::All(grant.images.len()),
        Err(e) => Pulled::Retry(e),
    }
}

async fn pull_with(
    config: &Path,
    grant: &RegistryGrant,
    docker: &dyn Docker,
    modules: &Path,
) -> Result<(), String> {
    private_dir(config).map_err(|e| format!("configuration directory: {e}"))?;
    docker
        .login(config, grant)
        .await
        .map_err(|e| format!("login to {}: {e}", grant.host))?;
    for image in &grant.images {
        docker
            .pull(config, image)
            .await
            .map_err(|e| format!("pull {image}: {e}"))?;
    }
    for m in &grant.modules {
        docker
            .up(config, &m.name, &modules.join(&m.name), &m.services)
            .await
            .map_err(|e| format!("start {}'s services: {e}", m.name))?;
    }
    drop_gone(config, grant, docker, modules).await
}

/// Stops each module placed before that the answer no longer hands (a
/// module removed, or an `every_machine` role gone: sdk decision 0019
/// point 5) and removes its folder; its volumes stay.
async fn drop_gone(
    config: &Path,
    grant: &RegistryGrant,
    docker: &dyn Docker,
    modules: &Path,
) -> Result<(), String> {
    let entries = std::fs::read_dir(modules).map_err(|e| format!("{}: {e}", modules.display()))?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let handed = grant.modules.iter().any(|m| m.name == name);
        if handed || name.ends_with(".new") || !entry.path().is_dir() {
            continue;
        }
        let dir = entry.path();
        if dir.join("compose.yml").is_file() {
            docker
                .down(config, &name, &dir)
                .await
                .map_err(|e| format!("stop {name}, no longer handed: {e}"))?;
        }
        remove(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        tracing::info!(module = %name, "no longer handed: stopped and its files removed");
    }
    Ok(())
}

/// A new, empty directory only its owner reads (0700).
fn private_dir(dir: &Path) -> std::io::Result<()> {
    remove(dir)?;
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

fn remove(dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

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

#[cfg(test)]
mod tests;
