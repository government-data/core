use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicU32, Ordering};

use super::*;
use crate::testing::TempDir;

struct Gate {
    bytes: Vec<u8>,
    asked: AtomicU32,
}

#[async_trait::async_trait]
impl NodeGate for Gate {
    async fn node_binary(&self, _: &Credentials, _: &str) -> Result<Vec<u8>, CallError> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        Ok(self.bytes.clone())
    }
}

fn gate(body: &str) -> Gate {
    Gate {
        bytes: format!("#!/bin/sh\n{body}\n").into_bytes(),
        asked: AtomicU32::new(0),
    }
}

fn identity() -> Credentials {
    Credentials {
        key_pem: String::new(),
        cert_pem: String::new(),
    }
}

/// A qd-node at `bin/qd-node` of `d`, its records under `d`.
fn running(d: &Path) -> NodeSelf {
    let bin = d.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let exe = bin.join("qd-node");
    std::fs::write(&exe, b"#!/bin/sh\necho qd-node 0.1.0\n").unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let sha = sha256_of(&exe).unwrap();
    NodeSelf::new(d, exe, sha)
}

#[tokio::test]
async fn the_offered_qd_node_is_checked_and_put_with_the_previous_kept() {
    let d = TempDir::new();
    let me = running(d.path());
    let g = gate("echo qd-node 0.1.0+t2");
    let offered = sha256_hex(&g.bytes);
    assert_eq!(me.step(me.sha256(), &g, &identity(), "").await, Step::Keep);
    assert_eq!(g.asked.load(Ordering::Relaxed), 0, "the same: not asked");

    let before = std::fs::read(d.path().join("bin/qd-node")).unwrap();
    assert_eq!(me.step(&offered, &g, &identity(), "").await, Step::Restart);
    assert_eq!(
        std::fs::read(d.path().join("bin/qd-node")).unwrap(),
        g.bytes
    );
    assert_eq!(
        std::fs::read(d.path().join("self-update/qd-node.prev")).unwrap(),
        before
    );
    let p = Record::read(&d.path().join("self-update/pending")).unwrap();
    assert_eq!(p.get("to_sha256"), Some(offered.as_str()));
    assert_eq!(p.get("to_version"), Some("0.1.0+t2"));
    assert_eq!(p.get("starts"), Some("0"));
    assert!(!d.path().join("bin/.qd-node.new").exists());

    // The new one starts on trial, and is kept once it reached the core.
    let new = NodeSelf::new(d.path(), d.path().join("bin/qd-node"), offered.clone());
    assert!(new.starting());
    new.confirm(true);
    assert!(!d.path().join("self-update/pending").exists());
    let r = Record::read(&d.path().join("self-update/replaced")).unwrap();
    assert_eq!(r.get("to_sha256"), Some(offered.as_str()));
    assert_eq!(new.report()["sha256"], offered.as_str());
    assert!(new.report().get("failed").is_none());
}

#[tokio::test]
async fn a_binary_that_does_not_answer_or_match_is_refused_and_reported() {
    let d = TempDir::new();
    let me = running(d.path());
    let g = gate("echo broken >&2; exit 2");
    let offered = sha256_hex(&g.bytes);
    assert_eq!(me.step(&offered, &g, &identity(), "").await, Step::Keep);
    assert_eq!(me.step(&offered, &g, &identity(), "").await, Step::Keep);
    assert_eq!(g.asked.load(Ordering::Relaxed), 1, "not tried again");
    let failed = &me.report()["failed"];
    assert_eq!(failed["sha256"], offered.as_str());
    assert!(
        failed["reason"].as_str().unwrap().contains("broken"),
        "{failed}"
    );
    assert!(!d.path().join("self-update/pending").exists());

    let wrong = me.step(&"0".repeat(64), &gate("x"), &identity(), "").await;
    assert_eq!(wrong, Step::Keep);
    assert!(me.report()["failed"]["reason"]
        .as_str()
        .unwrap()
        .contains("its SHA-256 is"));
}

fn guard(d: &Path, what: &str, exit: Option<&str>) {
    let mut c = std::process::Command::new("sh");
    c.arg(d.join("self-update/guard")).arg(what);
    if let Some(status) = exit {
        c.env("SERVICE_RESULT", "exit-code")
            .env("EXIT_CODE", "exited")
            .env("EXIT_STATUS", status);
    }
    assert!(c.status().unwrap().success());
}

#[tokio::test]
async fn the_guard_puts_the_previous_qd_node_back_after_two_failed_starts() {
    let d = TempDir::new();
    let me = running(d.path());
    std::fs::create_dir_all(d.path().join("self-update")).unwrap();
    // The unit's files, without daemon-reload: written by hand here.
    std::fs::write(d.path().join("self-update/guard"), GUARD).unwrap();
    let dropin = drop_in(&d.path().join("self-update/guard"));
    assert!(dropin.contains("ExecStartPre=-") && dropin.contains("Type=notify"));
    let before = std::fs::read(d.path().join("bin/qd-node")).unwrap();
    let g = gate("echo qd-node 0.1.0+t3");
    let offered = sha256_hex(&g.bytes);
    assert_eq!(me.step(&offered, &g, &identity(), "").await, Step::Restart);
    guard(d.path(), "stop", Some("75"));
    for _ in 0..2 {
        guard(d.path(), "start", None);
        guard(d.path(), "stop", Some("1"));
    }
    assert_eq!(
        std::fs::read(d.path().join("bin/qd-node")).unwrap(),
        g.bytes
    );
    guard(d.path(), "start", None);
    assert_eq!(std::fs::read(d.path().join("bin/qd-node")).unwrap(), before);
    assert!(!d.path().join("self-update/pending").exists());

    // The previous one starts: it keeps the record, reports it and does not
    // take that binary again.
    assert!(!me.starting());
    let failed = &me.report()["failed"];
    assert_eq!(failed["sha256"], offered.as_str());
    let why = failed["reason"].as_str().unwrap();
    assert!(why.contains("2 times") && why.contains("exited 1"), "{why}");
    assert_eq!(me.step(&offered, &g, &identity(), "").await, Step::Keep);
    assert_eq!(g.asked.load(Ordering::Relaxed), 1);
}

#[test]
fn its_version_names_the_build_when_there_is_one() {
    assert!(version_line().starts_with("qd-node "));
    assert!(version().starts_with(env!("CARGO_PKG_VERSION")));
}
