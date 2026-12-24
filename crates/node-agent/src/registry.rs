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

mod cli;
pub use cli::DockerCli;

/// How often a machine asks when it got an answer, or its role has none.
pub const ASK_EVERY: Duration = Duration::from_secs(6 * 3600);
/// How soon it asks again when the core holds no token, did not answer, or
/// its role's services did not start (a provider's secret not there yet,
/// on a new installation, is usually there within a minute or two).
pub const RETRY_AFTER: Duration = Duration::from_secs(2 * 60);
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
    /// What this answer stands for (`GET /internal/machines/role-state`'s
    /// revision): reported back once it runs ([`crate::rollout`]). None
    /// from a core that predates it.
    #[serde(default)]
    pub revision: Option<String>,
    /// Every installed module, by name; `None` from a core that predates
    /// it. A module placed here that `modules` leaves out is removed only
    /// when this says it was removed from the installation (not named) or
    /// no longer declares the role (named, not `withheld`): see
    /// [`gone`].
    #[serde(default)]
    pub installed: Option<Vec<String>>,
    /// Installed modules that declare the role but whose role the core
    /// could not be told: kept as they run.
    #[serde(default)]
    pub withheld: Vec<String>,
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
    /// Whether `image` is already on the machine (`docker image inspect`):
    /// an image pinned by digest that is here is not pulled again.
    async fn has_image(&self, _config: &Path, _image: &str) -> bool {
        false
    }
    /// `docker --config <config> compose --project-name <module>
    /// --project-directory <dir> --file <dir>/compose.yml --file
    /// <dir>/hosts.yml up --detach --no-build --wait <services>`: the
    /// role's services of a module, resolving the other machines' names,
    /// waiting for their healthchecks, `--no-recreate`: the module's files
    /// are unchanged (what Compose would still find changed, the other
    /// machines' names, reaches the containers in place); one that is
    /// stopped is started, one that is missing created.
    async fn up(
        &self,
        config: &Path,
        module: &str,
        dir: &Path,
        services: &[String],
    ) -> Result<(), String>;
    /// [`Docker::up`] with `--force-recreate`: the module's files changed
    /// since its containers were created (a bind-mounted one Compose does
    /// not compare).
    async fn recreate(
        &self,
        config: &Path,
        module: &str,
        dir: &Path,
        services: &[String],
    ) -> Result<(), String> {
        self.up(config, module, dir, services).await
    }
    /// Each container of the module's `services` as `compose ps --all`
    /// lists it ([`crate::rollout`]).
    async fn states(
        &self,
        _module: &str,
        _dir: &Path,
        _services: &[String],
    ) -> Result<Vec<crate::rollout::Container>, String> {
        Ok(Vec::new())
    }
    /// `docker logs --tail 50 <container>`: its output and errors as one
    /// (a service's own errors go to Docker's standard error).
    async fn logs(&self, _container: &str) -> Result<String, String> {
        Ok(String::new())
    }
    /// Each running container of the Compose project `module`: its
    /// service and its hosts file (Docker's `HostsPath`), where
    /// [`crate::role_hosts::sync_live`] writes the other machines' names.
    async fn hosts_files(&self, _module: &str) -> Result<Vec<(String, PathBuf)>, String> {
        Ok(Vec::new())
    }
    /// `docker --config <config> compose --project-name <module>
    /// --project-directory <dir> --file <dir>/compose.yml --file
    /// <dir>/hosts.yml down --remove-orphans`: a module no longer handed
    /// stops; its volumes stay.
    async fn down(&self, config: &Path, module: &str, dir: &Path) -> Result<(), String>;
    /// The named volumes the role's services of a module mount, made when
    /// missing and, while empty, given to `uid` ([`crate::role_volumes`]).
    async fn own_volumes(
        &self,
        module: &str,
        dir: &Path,
        services: &[String],
        uid: u32,
    ) -> Result<(), String>;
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
    pull_role_round(store, gate, docker).await.pulled
}

/// What a round did: how it ended, the revision its answer stands for,
/// and the modules it handed with their services.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Round {
    pub pulled: Pulled,
    pub revision: Option<String>,
    pub modules: Vec<(String, Vec<String>)>,
    /// A module whose services did not come up healthy, and why.
    pub failed: Option<(String, String)>,
    /// The other machines its grant named (`hosts.yml`); `None` without one.
    pub machines: Option<Vec<crate::role_hosts::Host>>,
    /// Per module, the names its `hosts.yml` gave before this round wrote
    /// it: taken out of its containers' hosts files too.
    pub hosts_before: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
}

/// [`pull_role`], saying what the round handed.
pub async fn pull_role_round(
    store: &FileStore,
    gate: &dyn RegistryGate,
    docker: &dyn Docker,
) -> Round {
    let round = |pulled| Round {
        pulled,
        revision: None,
        modules: Vec::new(),
        failed: None,
        machines: None,
        hosts_before: Default::default(),
    };
    let (identity, ca) = match identity(store) {
        Ok(found) => found,
        Err(e) => {
            let missing = matches!(store.current(), Ok(None)) || matches!(store.ca(), Ok(None));
            return round(if missing {
                Pulled::NoCertificate(e)
            } else {
                Pulled::Retry(format!("the certificate: {e}"))
            });
        }
    };
    let grant = match gate.registry(&identity, &ca).await {
        Ok(grant) => grant,
        Err(NoGrant::Pending) => return round(Pulled::Pending),
        Err(NoGrant::Call(CallError::Rejected(403) | CallError::Refused)) => {
            return round(Pulled::NotForRole)
        }
        Err(NoGrant::Call(e)) => return round(Pulled::Retry(format!("registry: {e}"))),
    };
    let mut out = Round {
        pulled: Pulled::All(grant.images.len()),
        revision: grant.revision.clone(),
        modules: grant
            .modules
            .iter()
            .map(|m| (m.name.clone(), m.services.clone()))
            .collect(),
        failed: None,
        machines: Some(grant.machines.clone()),
        hosts_before: grant
            .modules
            .iter()
            .map(|m| {
                let dir = store.path("modules").join(&m.name);
                (m.name.clone(), crate::role_hosts::names_in(&dir))
            })
            .collect(),
    };
    let local = crate::role_files::Local {
        machine_dir: store.dir().to_path_buf(),
        copies: store.path(crate::machine_copies::DIR),
        hosts: grant.machines.clone(),
        docker_gid: crate::role_files::docker_gid(Path::new(crate::role_files::DOCKER_SOCKET)),
        journal_gid: crate::role_files::journal_gid(Path::new(crate::role_files::JOURNAL)),
        drives: crate::role_files::Drives::from_env(),
    };
    if let Err(e) = crate::role_files::place(&store.path("modules"), &grant.modules, &local) {
        out.pulled = Pulled::Retry(format!("the role's files: {e}"));
        return out;
    }
    let config = store.path(&format!("docker-config-{}", std::process::id()));
    let modules = store.path("modules");
    let started = Started(store.path(STARTED));
    let pulled = pull_with(&config, &grant, docker, &modules, &started).await;
    if let Err(e) = remove(&config) {
        tracing::error!("the registry's configuration directory could not be removed: {e}");
    }
    match pulled {
        Ok(()) => {}
        Err(Failed::Start(module, e)) => {
            out.pulled = Pulled::Retry(format!("start {module}'s services: {}", headline(&e)));
            out.failed = Some((module, e));
        }
        // Docker's own lines were logged where it failed ([`DockerCli`]).
        Err(Failed::Other(e)) => out.pulled = Pulled::Retry(headline(&e).to_string()),
    }
    out
}

/// The first line of a Docker failure: what failed (`docker compose up
/// failed (exit 1)`), without the lines Docker wrote.
pub fn headline(error: &str) -> &str {
    error.lines().next().unwrap_or_default()
}

/// The lines Docker wrote on its standard error, masked and bounded, as
/// [`DockerCli`] puts them after a failure's first line; none without.
pub fn docker_said(error: &str) -> Option<&str> {
    error
        .split_once('\n')
        .map(|(_, rest)| rest.trim())
        .filter(|rest| !rest.is_empty())
}

/// Why a round's pull failed: a module's services that did not come up,
/// or anything before.
enum Failed {
    Start(String, String),
    Other(String),
}

/// Where each role module's fingerprint at its last successful `up` is
/// kept, in the agent's directory.
pub const STARTED: &str = "role-started.json";

/// `role-started.json`: a module is recreated when its folder's
/// fingerprint differs from the one its containers were created from (the
/// entry is removed before each `up` and written after it succeeds).
struct Started(std::path::PathBuf);

impl Started {
    fn read(&self) -> std::collections::BTreeMap<String, String> {
        std::fs::read(&self.0)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn set(&self, module: &str, fingerprint: Option<&str>) -> Result<(), String> {
        let mut all = self.read();
        match fingerprint {
            Some(f) => all.insert(module.to_string(), f.to_string()),
            None => all.remove(module),
        };
        let json = serde_json::to_vec_pretty(&all).map_err(|e| e.to_string())?;
        let partial = self.0.with_extension("partial");
        std::fs::write(&partial, json)
            .and_then(|()| std::fs::rename(&partial, &self.0))
            .map_err(|e| format!("{}: {e}", self.0.display()))
    }
}

/// A SHA-256 over every file under a module's folder, by path and content,
/// but its `hosts.yml`: the other machines' names reach the running
/// containers in place ([`crate::role_hosts::sync_live`]), so a machine
/// joining or retired recreates nothing (load test 2026-12-09, finding 7);
/// nor the lake's pools ([`crate::role_files::POOLS_FILE`]), which RustFS
/// takes live (core decision 0110).
pub fn fingerprint(dir: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) -> std::io::Result<()> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for e in entries {
            let kind = e.file_type()?;
            if kind.is_dir() {
                walk(&e.path(), out)?;
            } else {
                out.push(e.path());
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(dir, &mut files).map_err(|e| format!("{}: {e}", dir.display()))?;
    files.retain(|p| p != &dir.join("hosts.yml") && p != &dir.join(crate::role_files::POOLS_FILE));
    let mut hash = Sha256::new();
    for path in files {
        let rel = path
            .strip_prefix(dir)
            .unwrap_or(&path)
            .to_string_lossy()
            .into_owned();
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        hash.update((rel.len() as u64).to_be_bytes());
        hash.update(rel.as_bytes());
        hash.update((bytes.len() as u64).to_be_bytes());
        hash.update(&bytes);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

async fn pull_with(
    config: &Path,
    grant: &RegistryGrant,
    docker: &dyn Docker,
    modules: &Path,
    started: &Started,
) -> Result<(), Failed> {
    private_dir(config).map_err(|e| Failed::Other(format!("configuration directory: {e}")))?;
    // No login handed (sdk decision 0033): a registry read anonymously, or
    // one that knows the machine by its certificate (Docker's certs.d).
    if !grant.username.is_empty() {
        docker
            .login(config, grant)
            .await
            .map_err(|e| Failed::Other(format!("login to {}: {e}", grant.host)))?;
    }
    for image in &grant.images {
        // Pinned by digest and already here: nothing to fetch, and no call
        // to the registry. After the release origin moved (sdk decision
        // 0032) the token is the new registry's while the installed
        // version's images still name the old one: they keep running.
        if image.contains("@sha256:") && docker.has_image(config, image).await {
            continue;
        }
        docker.pull(config, image).await.map_err(|e| {
            let elsewhere = !image.starts_with(&format!("{}/", grant.host));
            Failed::Other(if elsewhere {
                format!(
                    "pull {image}: {e} (it is not in the registry the token is for, {}: \
                     a previous release origin's; update the installation to a version \
                     published at its new origin)",
                    grant.host
                )
            } else {
                format!("pull {image}: {e}")
            })
        })?;
    }
    let kept = started.read();
    for m in &grant.modules {
        let dir = modules.join(&m.name);
        docker
            .own_volumes(&m.name, &dir, &m.services, m.uid)
            .await
            .map_err(|e| Failed::Other(format!("{}'s volumes: {e}", m.name)))?;
        let now = fingerprint(&dir);
        let t = std::time::Instant::now();
        let ms = || u64::try_from(t.elapsed().as_millis()).unwrap_or(u64::MAX);
        match &now {
            Ok(f) if kept.get(&m.name) == Some(f) => {
                if let Err(e) = docker.up(config, &m.name, &dir, &m.services).await {
                    return Err(start_failed(docker, m, &dir, e, ms()).await);
                }
                tracing::info!(module = %m.name, step = "up", duration_ms = ms(), "unchanged: up");
            }
            _ => {
                started.set(&m.name, None).map_err(Failed::Other)?;
                if let Err(e) = docker.recreate(config, &m.name, &dir, &m.services).await {
                    return Err(start_failed(docker, m, &dir, e, ms()).await);
                }
                tracing::info!(
                    module = %m.name,
                    step = "recreated",
                    duration_ms = ms(),
                    "its files changed: its containers recreated"
                );
                if let Ok(f) = &now {
                    started.set(&m.name, Some(f)).map_err(Failed::Other)?;
                }
            }
        }
    }
    drop_gone(config, grant, docker, modules)
        .await
        .map_err(Failed::Other)
}

/// A module's services did not come up: logged at WARN with its failing
/// containers' last lines ([`crate::rollout::failing_lines`]), which the
/// report sends the core too.
async fn start_failed(
    docker: &dyn Docker,
    m: &crate::role_files::RoleModule,
    dir: &Path,
    e: String,
    duration_ms: u64,
) -> Failed {
    let lines = match docker.states(&m.name, dir, &m.services).await {
        Ok(all) => crate::rollout::failing_lines(docker, &all).await,
        Err(_) => None,
    };
    tracing::warn!(
        module = %m.name,
        duration_ms,
        cause = %headline(&e),
        lines = %lines.as_deref().unwrap_or_default(),
        "its services did not come up"
    );
    Failed::Start(m.name.clone(), e)
}

/// Why a module placed here that `grant` does not hand goes, or why it
/// stays (2026-12-24: an update whose package lacked a folder the lake's
/// `compose.yml` mounts left the lake role untold; the core handed the
/// lake machine nothing of it and qd-node removed the lake, 27 minutes
/// down). Only an explicit word of the core removes a running module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gone {
    /// Removed from the installation: the core's installed list does not
    /// name it.
    Removed,
    /// Installed, and it no longer declares this machine's role.
    RoleDropped,
    /// Kept: the core says why it hands nothing of it (its role was not
    /// told), or says nothing that explains it.
    Kept(&'static str),
}

/// What to do with `name`, placed here and not handed by `grant`.
pub fn gone(grant: &RegistryGrant, name: &str) -> Gone {
    if grant.withheld.iter().any(|w| w == name) {
        return Gone::Kept(
            "it declares this machine's role but the core could not be told it (see the \
             update agent's log on the master)",
        );
    }
    match &grant.installed {
        None => Gone::Kept("the core does not say which modules are installed"),
        Some(all) if all.is_empty() => Gone::Kept("the core names no installed module yet"),
        Some(all) if all.iter().any(|m| m == name) => Gone::RoleDropped,
        Some(_) => Gone::Removed,
    }
}

/// Stops each module placed before that the answer no longer hands and
/// the core says is gone ([`gone`]: removed from the installation, or an
/// `every_machine` role or this role no longer declared, sdk decision
/// 0019 point 5) and removes its folder; its volumes stay. One the core
/// does not explain is kept running, with a warning.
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
        let why = match gone(grant, &name) {
            Gone::Kept(why) => {
                tracing::warn!(
                    module = %name,
                    "the core hands nothing of this module: it is kept as it runs ({why})"
                );
                continue;
            }
            Gone::Removed => "removed from the installation",
            Gone::RoleDropped => "it no longer declares this machine's role",
        };
        let dir = entry.path();
        if dir.join("compose.yml").is_file() {
            docker
                .down(config, &name, &dir)
                .await
                .map_err(|e| format!("stop {name}, no longer handed: {e}"))?;
        }
        remove(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        tracing::info!(module = %name, reason = why, "no longer handed: stopped and its files removed");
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

#[cfg(test)]
mod tests;
