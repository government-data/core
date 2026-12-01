//! A role's critical volume dumped on its own machine before an update
//! (quality-sdk decision 0020, points 3, 4 and 7): the core asks by the
//! master's backup id, and the node checks free space first, stops the
//! module's running services, `cp`s each volume to
//! `<root>/<module>/<id>/<volume>.tar`, reads each back to its end marker
//! ([`archive`]), starts the services again and reports.
//!
//! - **Idempotent by id**: a dump already checked, or a failure already
//!   recorded, for the same id is the answer again, with nothing stopped.
//! - **Crash-safe**: `state.json` records the services stopped before they
//!   are stopped; [`recover`] starts them again and drops a dump left
//!   half-written (`<id>.new`), so a request still held is done again; a
//!   dump is renamed to `<id>` only once every volume checked.
//! - **One kept**: once a dump is checked, every older one of the module
//!   goes; a failed one leaves the last checked one as it was.
//! - **Free space first**: the volumes' size plus 10% must be free where
//!   the dumps go, or nothing is stopped.
//!
//! The outcome's error names volumes and services, never a path or data.

pub mod archive;
pub mod docker;
pub mod poll;
pub mod restore;

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// The record of a module's last request, beside its dumps.
pub const STATE: &str = "state.json";
/// A checked dump's list of volumes, inside it.
pub const CHECKED: &str = "checked.json";

/// A request the core holds for the machine.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Asked {
    pub module: String,
    pub id: String,
    pub volumes: Vec<AskedVolume>,
}

/// A volume to dump: where its service mounts it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AskedVolume {
    pub service: String,
    pub path: String,
    pub volume: String,
}

/// A volume dumped and checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dumped {
    pub volume: String,
    pub bytes: u64,
    pub sha256: String,
    /// Where its service mounts it, for a restore.
    pub service: String,
    pub path: String,
}

/// How a request ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Checked(Vec<Dumped>),
    Failed(String),
}

/// A mount of a service's container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    /// Inside the container.
    pub destination: String,
    /// On the host.
    pub source: PathBuf,
}

/// A module's Compose project on the machine.
#[async_trait]
pub trait Project: Send + Sync {
    /// The services of the module that run now.
    async fn running(&self, module: &str) -> Result<Vec<String>, String>;
    async fn stop(&self, module: &str, services: &[String]) -> Result<(), String>;
    async fn start(&self, module: &str, services: &[String]) -> Result<(), String>;
    /// `cp <service>:<path> -` into `file`, created 0600.
    async fn copy_out(
        &self,
        module: &str,
        service: &str,
        path: &str,
        file: &Path,
    ) -> Result<(), String>;
    /// `cp - <service>:<target>` from `file`.
    async fn copy_in(
        &self,
        module: &str,
        service: &str,
        target: &str,
        file: &Path,
    ) -> Result<(), String>;
    /// The mounts of the service's container.
    async fn mounts(&self, module: &str, service: &str) -> Result<Vec<Mount>, String>;
}

/// The machine's disks.
pub trait Disk: Send + Sync {
    /// Bytes free for the agent where `dir` is.
    fn free(&self, dir: &Path) -> Result<u64, String>;
    /// Bytes the files under each source take.
    fn used(&self, sources: &[PathBuf]) -> Result<u64, String>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
enum State {
    Dumping { id: String, stopped: Vec<String> },
    Failed { id: String, error: String },
    Checked { id: String },
}

/// The mounts of `mounts` at `path` or under it.
pub fn under<'a>(mounts: &'a [Mount], path: &str) -> Vec<&'a Mount> {
    let base = path.trim_end_matches('/');
    mounts
        .iter()
        .filter(|m| {
            m.destination == base
                || m.destination
                    .strip_prefix(base)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
        .collect()
}

/// A name that can be a file's: letters, digits, `-`, `_` and inner dots.
pub fn plain(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && !name.ends_with(".new")
        && name != STATE
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Do what `asked` asks, or say again how it ended.
pub async fn dump(project: &dyn Project, disk: &dyn Disk, root: &Path, asked: &Asked) -> Outcome {
    let named = plain(&asked.module)
        && plain(&asked.id)
        && !asked.volumes.is_empty()
        && asked
            .volumes
            .iter()
            .all(|v| plain(&v.volume) && plain(&v.service) && v.path.starts_with('/'));
    if !named {
        return Outcome::Failed("not a role backup's request".into());
    }
    let dir = root.join(&asked.module);
    if let Some(done) = answered(&dir, &asked.id) {
        return done;
    }
    if let Err(e) = private_dir(root).and_then(|()| private_dir(&dir)) {
        return Outcome::Failed(format!("the backup directory: {}", e.kind()));
    }
    recover_module(project, &dir, &asked.module).await;
    let outcome = match fits(project, disk, root, asked).await {
        Ok(()) => stopped_dump(project, &dir, asked).await,
        Err(e) => Outcome::Failed(e),
    };
    let state = match &outcome {
        Outcome::Checked(_) => State::Checked {
            id: asked.id.clone(),
        },
        Outcome::Failed(error) => State::Failed {
            id: asked.id.clone(),
            error: error.clone(),
        },
    };
    if let Err(e) = write_state(&dir, &state) {
        tracing::error!(module = %asked.module, "role backup: its state: {e}");
    }
    if let Outcome::Checked(_) = outcome {
        keep_only(&dir, &asked.id);
    }
    outcome
}

/// How the request of `id` ended, when it did.
fn answered(dir: &Path, id: &str) -> Option<Outcome> {
    if let Some(volumes) = read_checked(&dir.join(id)) {
        keep_only(dir, id);
        return Some(Outcome::Checked(volumes));
    }
    match read_state(dir) {
        Some(State::Failed { id: was, error }) if was == id => Some(Outcome::Failed(error)),
        _ => None,
    }
}

/// The volumes of the checked dump in `dump`, when it is one.
pub fn read_checked(dump: &Path) -> Option<Vec<Dumped>> {
    let bytes = std::fs::read(dump.join(CHECKED)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Whether the volumes fit where the dumps go, with a tenth to spare.
async fn fits(
    project: &dyn Project,
    disk: &dyn Disk,
    root: &Path,
    asked: &Asked,
) -> Result<(), String> {
    let mut sources = Vec::new();
    for v in &asked.volumes {
        let mounts = project
            .mounts(&asked.module, &v.service)
            .await
            .map_err(|e| format!("the mounts of {}: {e}", v.service))?;
        let found = under(&mounts, &v.path);
        if found.is_empty() {
            return Err(format!("{} is not mounted in {}", v.volume, v.service));
        }
        sources.extend(found.into_iter().map(|m| m.source.clone()));
    }
    let size = disk.used(&sources)?;
    let needed = size.saturating_add(size / 10);
    let free = disk.free(root)?;
    if free < needed {
        return Err(format!(
            "not enough free space for the dump: {needed} bytes needed, {free} free"
        ));
    }
    Ok(())
}

/// Stop, dump and check every volume, start again.
async fn stopped_dump(project: &dyn Project, dir: &Path, asked: &Asked) -> Outcome {
    let module = asked.module.as_str();
    let running = match project.running(module).await {
        Ok(running) => running,
        Err(e) => return Outcome::Failed(format!("which services run: {e}")),
    };
    let next = dir.join(format!("{}.new", asked.id));
    let begun = write_state(
        dir,
        &State::Dumping {
            id: asked.id.clone(),
            stopped: running.clone(),
        },
    )
    .and_then(|()| {
        remove(&next)?;
        private_dir(&next)
    });
    if let Err(e) = begun {
        return Outcome::Failed(format!("the backup directory: {}", e.kind()));
    }
    let dumped = match project.stop(module, &running).await {
        Ok(()) => dump_each(project, &next, asked).await,
        Err(e) => Err(format!("stopping the services: {e}")),
    };
    let started = project.start(module, &running).await;
    let outcome = match (dumped, started) {
        (Ok(volumes), Ok(())) => finish(dir, &next, &asked.id, volumes),
        (Err(e), _) => Err(e),
        (Ok(_), Err(e)) => Err(format!("starting the services again: {e}")),
    };
    match outcome {
        Ok(volumes) => Outcome::Checked(volumes),
        Err(e) => {
            let _ = remove(&next);
            Outcome::Failed(e)
        }
    }
}

async fn dump_each(
    project: &dyn Project,
    next: &Path,
    asked: &Asked,
) -> Result<Vec<Dumped>, String> {
    let mut volumes = Vec::new();
    for v in &asked.volumes {
        let file = next.join(format!("{}.tar", v.volume));
        project
            .copy_out(&asked.module, &v.service, &v.path, &file)
            .await
            .map_err(|e| format!("dumping {}: {e}", v.volume))?;
        let checked =
            archive::check(&file).map_err(|e| format!("the dump of {}: {e}", v.volume))?;
        volumes.push(Dumped {
            volume: v.volume.clone(),
            bytes: checked.bytes,
            sha256: checked.sha256,
            service: v.service.clone(),
            path: v.path.clone(),
        });
    }
    Ok(volumes)
}

/// Write the list into the dump and rename it to its id.
fn finish(dir: &Path, next: &Path, id: &str, volumes: Vec<Dumped>) -> Result<Vec<Dumped>, String> {
    let list = serde_json::to_vec_pretty(&volumes).map_err(|e| e.to_string())?;
    let done = dir.join(id);
    std::fs::write(next.join(CHECKED), list)
        .and_then(|()| remove(&done))
        .and_then(|()| std::fs::rename(next, &done))
        .map_err(|e| format!("keeping the dump: {}", e.kind()))?;
    Ok(volumes)
}

/// Every module's dump interrupted by a crash: its services started again
/// and its half-written dump removed.
pub async fn recover(project: &dyn Project, root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let module = entry.file_name().to_string_lossy().into_owned();
        if plain(&module) && entry.path().is_dir() {
            recover_module(project, &entry.path(), &module).await;
        }
    }
}

async fn recover_module(project: &dyn Project, dir: &Path, module: &str) {
    let Some(State::Dumping { id, stopped }) = read_state(dir) else {
        return;
    };
    tracing::warn!(%module, %id, "a role backup was interrupted: its services start again");
    if let Err(e) = project.start(module, &stopped).await {
        tracing::error!(%module, "the services stopped for a dump do not start: {e}");
        return;
    }
    // Not reported: the request, still held, is done again.
    let gone =
        remove(&dir.join(format!("{id}.new"))).and_then(|()| std::fs::remove_file(dir.join(STATE)));
    if let Err(e) = gone {
        tracing::error!(%module, "role backup: its interrupted dump: {}", e.kind());
    }
}

/// Removes every dump of the module but `id`.
fn keep_only(dir: &Path, id: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name != id && name != STATE && entry.path().is_dir() {
            if let Err(e) = remove(&entry.path()) {
                tracing::warn!("an older role backup could not be removed: {}", e.kind());
            }
        }
    }
}

fn read_state(dir: &Path) -> Option<State> {
    let bytes = std::fs::read(dir.join(STATE)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Written aside and renamed, so a crash leaves the old one or the new.
fn write_state(dir: &Path, state: &State) -> std::io::Result<()> {
    let aside = dir.join(format!("{STATE}.next"));
    let bytes = serde_json::to_vec(state).map_err(std::io::Error::other)?;
    std::fs::write(&aside, bytes)?;
    std::fs::rename(aside, dir.join(STATE))
}

/// A directory only its owner opens (0700), made when missing.
fn private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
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
pub(crate) mod tests;
