//! What a new machine is installed with (0029, 0066 step 11): the script
//! and the CA for anyone, the role's compose file for a usable join token,
//! which it does not use up, and the command built from the same hashes.

use auth_gateway::{InstallFile, InstallFiles, JoinGrant, JoinTokenCheck};

use crate::machines::Drives;

use super::*;

#[async_trait]
impl JoinTokenCheck for Memory {
    async fn usable(
        &self,
        hash: &str,
        now: SystemTime,
    ) -> Result<Option<JoinGrant>, RepositoryError> {
        let tokens = self.tokens.lock().unwrap();
        let row = tokens
            .rows
            .iter()
            .find(|r| r.0 == hash && !r.4 && r.3 > now);
        Ok(row.map(|r| JoinGrant {
            role: r.1,
            pool: r.2.clone(),
            node: r.5.clone(),
        }))
    }
}

/// A worker's compose file only, and a CA if `with_ca`.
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

    fn compose(&self, role: MachineRole) -> Option<InstallFile> {
        (role == TrinoWorker).then(|| file("services: {}", &"c".repeat(64)))
    }

    fn file(&self, role: MachineRole, name: &str) -> Option<InstallFile> {
        (role == TrinoWorker && name == "entry.sh").then(|| file("#!/bin/sh", &"e".repeat(64)))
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
    .with_install(Arc::new(Files { with_ca }), memory, url)
    .with_join_agent(Some("qd-master"), Some(node()));
    World {
        service,
        audit,
        clock,
    }
}

#[tokio::test]
async fn the_compose_file_is_given_for_a_usable_token_which_stays_usable() {
    let w = installing("https://qd.example/", true);
    let issued = w.issue().await;
    for _ in 0..2 {
        let compose = w.service.role_compose(&issued.token, TrinoWorker).await;
        assert_eq!(compose.unwrap().sha256, "c".repeat(64));
    }
    // Not used up: the machine joins with it afterwards, once.
    let from = origin();
    let joined = w.service.join(&issued.token, "worker-7", "csr", &from);
    assert_eq!(joined.await.unwrap().machine.name, "worker-7");
    let used = w.service.role_compose(&issued.token, TrinoWorker).await;
    assert_eq!(used, Err(InstallFileError::Refused));
    // Only the issue and the join were audited.
    use AuditEventType::*;
    let kinds = [JoinTokenIssued, JoinTokenUsed, CertificateIssued];
    assert_eq!(w.kinds(), kinds);
}

#[tokio::test]
async fn the_compose_file_is_refused_without_a_usable_token_of_its_role() {
    let w = installing("https://qd.example", true);
    let refused = Err(InstallFileError::Refused);
    let unknown = format!("qdj_{:0>43}", 9);
    for token in ["", "qdj_short", unknown.as_str()] {
        assert_eq!(w.service.role_compose(token, TrinoWorker).await, refused);
    }
    let late = w.issue().await;
    w.advance(JOIN_TOKEN_TTL);
    assert_eq!(
        w.service.role_compose(&late.token, TrinoWorker).await,
        refused
    );
    // A worker's token is not another role's.
    let issued = w.issue().await;
    let other = w.service.role_compose(&issued.token, TrinoCoordinator);
    assert_eq!(other.await, refused);
    // A role's own token, but no compose file for it yet.
    let s = &w.service;
    let (by, from) = (admin(), origin());
    let trino = s.issue_join_token(MachineRole::TrinoCoordinator, None, &by, &from);
    let trino = trino.await.unwrap();
    let none = s
        .role_compose(&trino.token, MachineRole::TrinoCoordinator)
        .await;
    assert_eq!(none, Err(InstallFileError::NotFound));
    // Without installation files, nothing.
    let bare = world()
        .service
        .role_compose(&issued.token, TrinoWorker)
        .await;
    assert_eq!(bare, Err(InstallFileError::Unavailable));
}

#[tokio::test]
async fn the_files_the_compose_names_are_given_on_the_same_terms() {
    let w = installing("https://qd.example", true);
    let issued = w.issue().await;
    let s = &w.service;
    for _ in 0..2 {
        let entry = s.role_file(&issued.token, TrinoWorker, "entry.sh").await;
        assert_eq!(entry.unwrap().sha256, "e".repeat(64));
    }
    let none = s.role_file(&issued.token, TrinoWorker, "other.sh").await;
    assert_eq!(none, Err(InstallFileError::NotFound));
    let refused = Err(InstallFileError::Refused);
    let other = s
        .role_file(&issued.token, TrinoCoordinator, "entry.sh")
        .await;
    assert_eq!(other, refused);
    assert_eq!(
        s.role_file("qdj_short", TrinoWorker, "entry.sh").await,
        refused
    );
    let from = origin();
    s.join(&issued.token, "worker-7", "csr", &from)
        .await
        .unwrap();
    let used = s.role_file(&issued.token, TrinoWorker, "entry.sh").await;
    assert_eq!(used, refused);
    let bare = world();
    let bare = bare
        .service
        .role_file(&issued.token, TrinoWorker, "entry.sh");
    assert_eq!(bare.await, Err(InstallFileError::Unavailable));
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
    let command = w.service.join_command(&issued, &none()).unwrap();
    assert_eq!(command.script_url, "https://qd.example/api/install/join.sh");
    assert_eq!(command.script_sha256, "5".repeat(64));
    assert_eq!(command.ca_sha256, "a".repeat(64));
    let expected = format!(
        "curl -fsS --proto '=https' -o qd-join.sh 'https://qd.example/api/install/join.sh' \\\n\
         && echo '{script}  qd-join.sh' | sha256sum -c - \\\n\
         && sh qd-join.sh --url 'https://qd.example' --internal-url 'https://qd-master/api' \\\n\
         \x20    --role trino-worker --ca-sha256 '{ca}' --token '{token}'",
        script = "5".repeat(64),
        ca = "a".repeat(64),
        token = issued.token,
    );
    assert_eq!(command.command, expected);
    assert_eq!(w.service.node_binary().unwrap().sha256, "d".repeat(64));
}

#[tokio::test]
async fn no_command_without_https_a_ca_a_node_agent_or_an_internal_name() {
    let issued = |w: &World| {
        let s = w.service.clone();
        async move {
            s.issue_join_token(TrinoWorker, None, &admin(), &origin())
                .await
        }
    };
    for url in [
        "http://qd.example",
        "https://",
        "https://qd.example/a b",
        "https://x'y",
    ] {
        let w = installing(url, true);
        let token = issued(&w).await.unwrap();
        assert_eq!(w.service.join_command(&token, &none()), None, "{url}");
    }
    let w = installing("https://qd.example", false);
    assert_eq!(
        w.service.join_command(&issued(&w).await.unwrap(), &none()),
        None
    );
    for (name, node) in [(None, Some(node())), (Some("qd-master"), None)] {
        let mut w = installing("https://qd.example", true);
        w.service = w.service.clone().with_join_agent(name, node);
        let token = issued(&w).await.unwrap();
        assert_eq!(w.service.join_command(&token, &none()), None);
    }
    // Any role a module may declare gets one.
    let w = installing("https://qd.example", true);
    let s = &w.service;
    let (by, from) = (admin(), origin());
    let lake = s.issue_join_token(MachineRole::LakeReplica, None, &by, &from);
    let command = s.join_command(&lake.await.unwrap(), &none()).unwrap();
    assert!(
        command.command.contains("--role lake-replica "),
        "{}",
        command.command
    );
}

fn none() -> Drives {
    Drives::default()
}
