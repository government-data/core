//! Each module's copy of the machine's certificate (quality-sdk decision
//! 0013, ruling C1): a role's containers run as the module's uid, which the
//! core hands with the role, and cannot read the agent's directory (root's,
//! 0700), so the agent copies the two files every module reads into
//! `<QD_AGENT_DIR>/machine-copies/<module>/`, which the module's `.env`
//! names as `QD_MACHINE_DIR`:
//!
//! - `ca.crt`, mode `0444`, and `machine.pem` (the certificate then the
//!   key), mode `0400`, owned by the uid;
//! - `revoked-serials` and `revoked-before`, mode `0444`, once the core
//!   gave them
//!   ([`crate::revoked`]): the gates that check certificates without the
//!   core read it; while the agent has none, a copy keeps what it had;
//! - the folder owned by the uid, mode `0500`, outside the module's folder,
//!   which each registry round replaces: a container keeps the folder it
//!   mounted;
//! - each file written aside in the folder and renamed, and only when its
//!   bytes, owner or mode differ, so a container that watches the folder
//!   (RustFS's TLS reload, the gates' Traefik) sees whole files.
//!
//! A renewal replaces the source; [`sync`] brings every copy up to it. No
//! content reaches a log or an error.

use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

/// The files copied, with their modes.
pub const FILES: [(&str, u32); 2] = [("ca.crt", 0o444), ("machine.pem", 0o400)];
/// Copied when the agent has them.
pub const OPTIONAL: [(&str, u32); 2] = [
    (crate::revoked::FILE, 0o444),
    (crate::revoked::BEFORE_FILE, 0o444),
];
/// The copies' folder in the agent's directory.
pub const DIR: &str = "machine-copies";

fn io<'a>(path: &'a Path, step: &'a str) -> impl FnOnce(std::io::Error) -> String + 'a {
    move |e| format!("{} ({step}): {e}", path.display())
}

/// `source`'s files copied into `dir`, owned by `uid`; whether any file was
/// written.
pub fn copy(source: &Path, dir: &Path, uid: u32) -> Result<bool, String> {
    std::fs::create_dir_all(dir).map_err(io(dir, "make the copy's folder"))?;
    // Writable while the files are written, by whoever owns it.
    set_mode(dir, 0o700)?;
    let mut wrote = false;
    let mut copied = Ok(());
    for (name, mode) in FILES {
        let from = source.join(name);
        copied = std::fs::read(&from)
            .map_err(io(&from, "read"))
            .and_then(|bytes| put(dir, name, &bytes, mode, uid))
            .map(|w| wrote |= w);
        if copied.is_err() {
            break;
        }
    }
    if copied.is_ok() {
        for (name, mode) in OPTIONAL {
            let from = source.join(name);
            if !from.is_file() {
                continue;
            }
            copied = std::fs::read(&from)
                .map_err(io(&from, "read"))
                .and_then(|bytes| put(dir, name, &bytes, mode, uid))
                .map(|w| wrote |= w);
            if copied.is_err() {
                break;
            }
        }
    }
    let closed = set_mode(dir, 0o500);
    copied?;
    closed?;
    give(dir, uid)?;
    Ok(wrote)
}

/// Every copy under `root` brought up to `source`, each kept with the owner
/// of its folder: the modules whose copy was written, and each that failed
/// with why (the others go on).
pub fn sync(source: &Path, root: &Path) -> (Vec<String>, Vec<(String, String)>) {
    let (mut written, mut failed) = (Vec::new(), Vec::new());
    let Ok(entries) = std::fs::read_dir(root) else {
        return (written, failed);
    };
    let mut dirs: Vec<_> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    dirs.sort();
    for dir in dirs {
        let module = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let copied = std::fs::metadata(&dir)
            .map_err(io(&dir, "read its owner"))
            .and_then(|meta| copy(source, &dir, meta.uid()));
        match copied {
            Ok(true) => written.push(module),
            Ok(false) => {}
            Err(e) => failed.push((module, e)),
        }
    }
    (written, failed)
}

fn set_mode(path: &Path, mode: u32) -> Result<(), String> {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(io(path, "set its mode"))
}

/// `dir/name` with `bytes`, `mode` and owner `uid`, unless it already is:
/// written aside, synced and renamed. Whether it was written.
fn put(dir: &Path, name: &str, bytes: &[u8], mode: u32, uid: u32) -> Result<bool, String> {
    let file = dir.join(name);
    if let Ok(meta) = std::fs::symlink_metadata(&file) {
        let same = meta.is_file()
            && meta.uid() == uid
            && meta.permissions().mode() & 0o7777 == mode
            && std::fs::read(&file).is_ok_and(|b| b == bytes);
        if same {
            return Ok(false);
        }
    }
    let tmp = dir.join(format!(".{name}.tmp"));
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(io(&tmp, "create"))?;
    let written = f
        .write_all(bytes)
        .and_then(|()| f.sync_all())
        .map_err(io(&tmp, "write"))
        .and_then(|()| give(&tmp, uid))
        .and_then(|()| set_mode(&tmp, mode))
        .and_then(|()| std::fs::rename(&tmp, &file).map_err(io(&file, "rename into place")));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.map(|()| true)
}

/// `path` owned by `uid`: only root gives a file to another user.
pub(crate) fn give(path: &Path, uid: u32) -> Result<(), String> {
    let owner = std::fs::metadata(path)
        .map_err(io(path, "read its owner"))?
        .uid();
    if owner == uid {
        return Ok(());
    }
    std::os::unix::fs::chown(path, Some(uid), None).map_err(io(path, "set its owner"))
}

#[cfg(test)]
mod tests;
