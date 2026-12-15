use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use super::*;
use crate::testing::TempDir;

fn mode(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o7777
}

fn names(dir: &Path) -> Vec<String> {
    let mut n: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    n.sort();
    n
}

/// The agent's directory with a certificate, and the uid tests run as.
fn agent(dir: &TempDir, pem: &str) -> (PathBuf, u32) {
    let source = dir.path().join("agent");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("ca.crt"), "ca").unwrap();
    std::fs::write(source.join("machine.pem"), pem).unwrap();
    std::fs::write(source.join("machine.key"), "not copied").unwrap();
    let uid = std::fs::metadata(&source).unwrap().uid();
    (source, uid)
}

#[test]
fn a_copy_is_the_two_files_owned_by_the_uid_in_a_folder_0500() {
    let dir = TempDir::new();
    let (source, uid) = agent(&dir, "first");
    let root = source.join(DIR);
    let copy_dir = root.join("query-trino");
    assert!(copy(&source, &copy_dir, uid).unwrap());
    assert_eq!(mode(&copy_dir), 0o500);
    assert_eq!(names(&copy_dir), ["ca.crt", "machine.pem"]);
    assert_eq!(mode(&copy_dir.join("ca.crt")), 0o444);
    assert_eq!(mode(&copy_dir.join("machine.pem")), 0o400);
    for f in ["ca.crt", "machine.pem"] {
        assert_eq!(std::fs::metadata(copy_dir.join(f)).unwrap().uid(), uid);
    }
    assert!(
        !copy(&source, &copy_dir, uid).unwrap(),
        "unchanged: not written"
    );
}

#[test]
fn a_renewal_reaches_every_copy_and_a_missing_source_keeps_the_copy() {
    let dir = TempDir::new();
    let (source, uid) = agent(&dir, "first");
    let root = source.join(DIR);
    copy(&source, &root.join("lake-rustfs"), uid).unwrap();
    copy(&source, &root.join("query-trino"), uid).unwrap();
    assert_eq!(sync(&source, &root), (vec![], vec![]));
    std::fs::write(source.join("machine.pem"), "renewed").unwrap();
    let (written, failed) = sync(&source, &root);
    assert_eq!(written, ["lake-rustfs", "query-trino"]);
    assert!(failed.is_empty());
    let pem = root.join("query-trino/machine.pem");
    assert_eq!(std::fs::read_to_string(&pem).unwrap(), "renewed");
    assert_eq!(mode(&pem), 0o400);
    std::fs::remove_file(source.join("machine.pem")).unwrap();
    let (_, failed) = sync(&source, &root);
    assert_eq!(failed.len(), 2);
    assert!(failed[0].1.contains("machine.pem (read)"), "{failed:?}");
    assert_eq!(std::fs::read_to_string(&pem).unwrap(), "renewed");
    assert_eq!(names(&root.join("query-trino")), ["ca.crt", "machine.pem"]);
    assert_eq!(mode(&root.join("query-trino")), 0o500);
}

#[test]
fn another_user_s_copy_is_refused_unless_root() {
    let dir = TempDir::new();
    let (source, uid) = agent(&dir, "first");
    if uid == 0 {
        return;
    }
    let root = source.join(DIR);
    let err = copy(&source, &root.join("m"), uid + 1).unwrap_err();
    assert!(err.contains("set its owner"), "{err}");
}

#[test]
fn the_revoked_list_is_copied_once_the_agent_has_it_and_kept_while_it_has_none() {
    let dir = TempDir::new();
    let (source, uid) = agent(&dir, "first");
    let copy_dir = source.join(DIR).join("lake-rustfs");
    copy(&source, &copy_dir, uid).unwrap();
    assert_eq!(names(&copy_dir), ["ca.crt", "machine.pem"]);
    crate::revoked::write(&source, &["ab12".into()]).unwrap();
    assert!(copy(&source, &copy_dir, uid).unwrap());
    assert_eq!(
        names(&copy_dir),
        ["ca.crt", "machine.pem", "revoked-serials"]
    );
    assert_eq!(mode(&copy_dir.join("revoked-serials")), 0o444);
    let copied = std::fs::read_to_string(copy_dir.join("revoked-serials")).unwrap();
    assert!(copied.ends_with("ab12\n"));
    std::fs::remove_file(source.join("revoked-serials")).unwrap();
    assert!(!copy(&source, &copy_dir, uid).unwrap());
    assert!(copy_dir.join("revoked-serials").is_file(), "kept");
}
