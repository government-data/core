//! `qd-node restore <module> <id>` (quality-sdk decision 0020, point 8, for
//! the pilot a person's command on the role's machine): the checked dump
//! `<root>/<module>/<id>/` put back. Each archive's SHA-256 is checked
//! against the dump's list first, so a damaged dump changes nothing; then
//! the module's running services stop, each volume is emptied and its
//! archive copied in (`cp - <service>:<parent of path>`, decision 0003
//! point 5), and the services start again.
//!
//! The volume is emptied on the host, where Docker keeps its mounts
//! (`qd-node` runs as root there): every entry under each mount's source,
//! except the mount points of the mounts nested in it (a lake's
//! `/data/1..N` drives), which keep their own data until their turn. The
//! master's agent uses a helper image instead; the machine has none.

use std::path::{Path, PathBuf};

use super::{archive, read_checked, under, Mount, Project};

/// Put back `module`'s dump `id` from `root`.
pub async fn restore(
    project: &dyn Project,
    root: &Path,
    module: &str,
    id: &str,
) -> Result<usize, String> {
    if !super::plain(module) || !super::plain(id) {
        return Err("not a module's name and a backup's id".into());
    }
    let dump = root.join(module).join(id);
    let volumes = read_checked(&dump).ok_or_else(|| format!("no checked dump {id} of {module}"))?;
    for v in &volumes {
        let got = archive::check(&dump.join(format!("{}.tar", v.volume)))
            .map_err(|e| format!("the dump of {}: {e}", v.volume))?;
        if got.sha256 != v.sha256 {
            return Err(format!("the dump of {} is not the one checked", v.volume));
        }
    }
    let running = project.running(module).await?;
    project.stop(module, &running).await?;
    let mut put = Ok(());
    for v in &volumes {
        put = put_back(project, &dump, module, v).await;
        if put.is_err() {
            break;
        }
    }
    let started = project.start(module, &running).await;
    put?;
    started.map_err(|e| format!("restored, but the services do not start: {e}"))?;
    Ok(volumes.len())
}

async fn put_back(
    project: &dyn Project,
    dump: &Path,
    module: &str,
    v: &super::Dumped,
) -> Result<(), String> {
    let mounts = project.mounts(module, &v.service).await?;
    let found: Vec<Mount> = under(&mounts, &v.path).into_iter().cloned().collect();
    if found.is_empty() {
        return Err(format!("{} is not mounted in {}", v.volume, v.service));
    }
    empty(&found).map_err(|e| format!("emptying {}: {e}", v.volume))?;
    let parent = Path::new(&v.path)
        .parent()
        .unwrap_or(Path::new("/"))
        .display()
        .to_string();
    let file = dump.join(format!("{}.tar", v.volume));
    project
        .copy_in(module, &v.service, &parent, &file)
        .await
        .map_err(|e| format!("copying {} in: {e}", v.volume))
}

/// Removes everything under each mount's source but the mount points of
/// the others nested in it.
pub fn empty(mounts: &[Mount]) -> std::io::Result<()> {
    for m in mounts {
        for entry in std::fs::read_dir(&m.source)? {
            let entry = entry?;
            let inside = format!(
                "{}/{}",
                m.destination.trim_end_matches('/'),
                entry.file_name().to_string_lossy()
            );
            let holds_mount = mounts.iter().any(|o| {
                o.destination == inside
                    || o.destination
                        .strip_prefix(&inside)
                        .is_some_and(|r| r.starts_with('/'))
            });
            if holds_mount {
                continue;
            }
            let path: PathBuf = entry.path();
            if entry.file_type()?.is_dir() {
                std::fs::remove_dir_all(&path)?;
            } else {
                std::fs::remove_file(&path)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "restore_tests.rs"]
mod tests;
