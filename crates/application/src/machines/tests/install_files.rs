//! What a new machine is installed with (0029, 0066 step 11): the script
//! and the CA for anyone, and the command built from the same hashes.

use auth_gateway::{InstallFile, InstallFiles};

use super::*;

/// The script, and a CA if `with_ca`.
struct Files {
    with_ca: bool,
}

fn file(body: &str, sha256: &str) -> InstallFile {
    InstallFile {
        body: body.into(),
        sha256: sha256.into(),
    }
}

impl InstallFiles for Files {
    fn script(&self) -> InstallFile {
        file("#!/bin/sh", &"5".repeat(64))
    }

    fn ca(&self) -> Option<InstallFile> {
        self.with_ca.then(|| file("ca", &"a".repeat(64)))
    }
}

fn node() -> crate::machines::NodeBinary {
    crate::machines::NodeBinary {
        bytes: Arc::new(b"qd-node".to_vec()),
        sha256: "d".repeat(64),
    }
}

pub(super) fn installing(url: &str, with_ca: bool) -> World {
    let memory = Arc::new(Memory::default());
    let audit = Arc::new(Audit::default());
    let clock = Arc::new(FixedClock(Mutex::new(SystemTime::UNIX_EPOCH)));
    let service = MachinesService::new(
        memory.clone(),
        Arc::new(Mint::default()),
        audit.clone(),
        clock.clone(),
    )
    .with_signer(Arc::new(Signer::default()))
    .with_install(Arc::new(Files { with_ca }), url)
    .with_join_agent(Some("qd-master"), Some(node()));
    World {
        service,
        audit,
        clock,
    }
}

#[tokio::test]
async fn the_script_and_the_ca_are_the_files_with_their_hashes() {
    let w = installing("https://qd.example", true);
    assert_eq!(w.service.join_script().unwrap().sha256, "5".repeat(64));
    assert_eq!(w.service.install_ca().unwrap().body, "ca");
    let without_ca = installing("https://qd.example", false);
    assert_eq!(without_ca.service.install_ca(), None);
    assert_eq!(world().service.join_script(), None);
}

#[tokio::test]
async fn the_command_holds_the_hashes_the_routes_serve() {
    let w = installing("https://qd.example/", true);
    let issued = w.issue().await;
    let command = w.service.join_command(&issued).unwrap();
    assert_eq!(command.script_url, "https://qd.example/api/install/join.sh");
    assert_eq!(command.script_sha256, "5".repeat(64));
    assert_eq!(command.ca_sha256, "a".repeat(64));
    let expected = format!(
        "curl -fsSk --proto '=https' -o qd-join.sh 'https://qd.example/api/install/join.sh' \\\n\
         && echo '{script}  qd-join.sh' | sha256sum -c - \\\n\
         && sh qd-join.sh --url 'https://qd.example' --internal-url 'https://qd-master/api' \\\n\
         \x20    --role trino-worker --ca-sha256 '{ca}' --token '{token}'",
        script = "5".repeat(64),
        ca = "a".repeat(64),
        token = issued.token,
    );
    assert_eq!(command.command, expected);
    assert_eq!(w.service.node_binary().unwrap().sha256, "d".repeat(64));
    // A lake pool's token is for one node: the command names it.
    let mut node = issued.clone();
    node.node = Some("lake-2".into());
    let command = w.service.join_command(&node).unwrap().command;
    assert!(
        command.ends_with(&format!("--token '{}' --name 'lake-2'", issued.token)),
        "{command}"
    );
    // ... and asks for the older drives of a pool, never DRBD's one disk.
    assert!(
        command.contains("&& QD_JOIN_LAKE_DRIVES=xfs sh qd-join.sh "),
        "{command}"
    );
    assert!(
        !w.service
            .join_command(&issued)
            .unwrap()
            .command
            .contains("QD_JOIN_LAKE_DRIVES"),
        "only a pool's node"
    );
}

#[tokio::test]
async fn the_command_carries_the_master_s_address_when_it_is_known() {
    // A master named `core` with no DNS entry (manual install of
    // 2026-12-15): the download goes to its address, and join.sh writes
    // its names there.
    let mut w = installing("https://qd.example", true);
    w.service = w.service.clone().with_master_address(Some(" 10.80.0.10 "));
    let issued = w.issue().await;
    let command = w.service.join_command(&issued).unwrap().command;
    assert!(
        command
            .starts_with("curl -fsSk --proto '=https' --connect-to '::10.80.0.10:' -o qd-join.sh "),
        "{command}"
    );
    assert!(
        command.ends_with(&format!(
            "--token '{}' --master-address '10.80.0.10'",
            issued.token
        )),
        "{command}"
    );
    w.service = w.service.clone().with_master_address(Some("fd00::10"));
    let command = w.service.join_command(&issued).unwrap().command;
    assert!(
        command.contains("--connect-to '::[fd00::10]:'"),
        "{command}"
    );
    assert!(
        command.ends_with("--master-address 'fd00::10'"),
        "{command}"
    );
    for none in [None, Some(""), Some("core; rm -rf /")] {
        w.service = w.service.clone().with_master_address(none);
        let command = w.service.join_command(&issued).unwrap().command;
        assert!(
            !command.contains("--connect-to") && !command.contains("--master-address"),
            "{none:?}: {command}"
        );
    }
}

#[tokio::test]
async fn no_command_without_https_a_ca_a_node_agent_or_an_internal_name() {
    let issued = |w: &World| {
        let s = w.service.clone();
        async move { s.issue_join_token(TrinoWorker, &admin(), &origin()).await }
    };
    for url in [
        "http://qd.example",
        "https://",
        "https://qd.example/a b",
        "https://x'y",
    ] {
        let w = installing(url, true);
        let token = issued(&w).await.unwrap();
        assert_eq!(w.service.join_command(&token), None, "{url}");
    }
    let w = installing("https://qd.example", false);
    assert_eq!(w.service.join_command(&issued(&w).await.unwrap()), None);
    for (name, node) in [(None, Some(node())), (Some("qd-master"), None)] {
        let mut w = installing("https://qd.example", true);
        w.service = w.service.clone().with_join_agent(name, node);
        let token = issued(&w).await.unwrap();
        assert_eq!(w.service.join_command(&token), None);
    }
    // Any role a module may declare gets one.
    let w = installing("https://qd.example", true);
    let s = &w.service;
    let (by, from) = (admin(), origin());
    let lake = s.issue_join_token(MachineRole::LakeReplica, &by, &from);
    let command = s.join_command(&lake.await.unwrap()).unwrap();
    assert!(
        command.command.contains("--role lake-replica "),
        "{}",
        command.command
    );
}
