use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::SystemTime;

use super::*;
use crate::cert::tests::TestCa;
use crate::testing::TempDir;

const YEAR: Duration = Duration::from_secs(365 * 24 * 3600);
const PASSWORD: &str = "registry-password";

/// The core's route: answers given in turn.
#[derive(Default)]
struct Gate(Mutex<VecDeque<Result<RegistryGrant, NoGrant>>>);

#[async_trait]
impl RegistryGate for Gate {
    async fn registry(&self, _: &Credentials, _: &str) -> Result<RegistryGrant, NoGrant> {
        let next = self.0.lock().unwrap().pop_front();
        next.unwrap_or(Err(CallError::Unavailable(503).into()))
    }
}

/// Docker: what it was asked, the directory's mode at each call, and a
/// pull that fails when told.
#[derive(Default)]
struct FakeDocker {
    calls: Mutex<Vec<String>>,
    fail_pull: bool,
    fail_volumes: bool,
}

impl FakeDocker {
    fn seen(&self, config: &Path, call: String) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(config).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{call}");
        }
        assert!(
            std::fs::read_dir(config).is_ok(),
            "{call}: the directory exists"
        );
        self.calls.lock().unwrap().push(call);
    }
}

#[async_trait]
impl Docker for FakeDocker {
    async fn login(&self, config: &Path, grant: &RegistryGrant) -> Result<(), String> {
        assert_eq!(grant.password, PASSWORD);
        std::fs::write(config.join("config.json"), "{\"auths\":{}}").unwrap();
        self.seen(config, format!("login {} {}", grant.username, grant.host));
        Ok(())
    }

    async fn pull(&self, config: &Path, image: &str) -> Result<(), String> {
        self.seen(config, format!("pull {image}"));
        if self.fail_pull {
            Err("manifest unknown".into())
        } else {
            Ok(())
        }
    }

    async fn up(
        &self,
        config: &Path,
        module: &str,
        dir: &Path,
        services: &[String],
    ) -> Result<(), String> {
        assert!(
            dir.join("compose.yml").is_file(),
            "its files are in place first"
        );
        self.seen(config, format!("up {module} {}", services.join(",")));
        Ok(())
    }

    async fn own_volumes(
        &self,
        module: &str,
        dir: &Path,
        services: &[String],
        uid: u32,
    ) -> Result<(), String> {
        assert!(dir.join("compose.yml").is_file(), "its files first");
        assert_eq!(uid, me(), "the role's uid");
        let call = format!("volumes {module} {}", services.join(","));
        self.calls.lock().unwrap().push(call);
        if self.fail_volumes {
            Err("volume spill: not given".into())
        } else {
            Ok(())
        }
    }

    async fn down(&self, config: &Path, module: &str, dir: &Path) -> Result<(), String> {
        assert!(
            dir.join("compose.yml").is_file(),
            "down before its files go"
        );
        self.seen(config, format!("down {module}"));
        Ok(())
    }
}

struct World {
    dir: TempDir,
    store: FileStore,
}

fn world() -> World {
    let dir = TempDir::new();
    let store = FileStore::open(dir.path()).unwrap();
    let ca = TestCa::new();
    store.write_ca(&ca.cert_pem).unwrap();
    store
        .store_next(&ca.credentials(SystemTime::now(), YEAR))
        .unwrap();
    store.promote().unwrap();
    World { dir, store }
}

/// The uid the tests run as: the owner the copies may be given.
fn me() -> u32 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(TempDir::new().path()).unwrap().uid()
}

fn grant() -> RegistryGrant {
    RegistryGrant {
        host: "registry.example.com".into(),
        username: "AWS".into(),
        password: PASSWORD.into(),
        expires_at: "2026-11-25T18:00:00Z".into(),
        images: vec![
            "registry.example.com/a@sha256:aa".into(),
            "registry.example.com/b@sha256:bb".into(),
        ],
        modules: vec![crate::role_files::RoleModule {
            name: "lake-rustfs".into(),
            version: "0.2.1".into(),
            services: vec!["rustfs".into(), "gate".into()],
            files: vec![role_file("compose.yml", b"services: {}\n")],
            env: Default::default(),
            secrets: Default::default(),
            uid: me(),
        }],
        machines: Vec::new(),
    }
}

fn role_file(path: &str, bytes: &[u8]) -> crate::role_files::RoleFile {
    use base64::Engine as _;
    use sha2::{Digest, Sha256};
    crate::role_files::RoleFile {
        path: path.into(),
        sha256: Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
        content_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
        executable: false,
    }
}

/// No configuration directory is left in the agent's.
fn none_left(w: &World) {
    let left: Vec<_> = std::fs::read_dir(w.dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with("docker-config"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[tokio::test]
async fn an_answer_logs_in_pulls_each_image_and_removes_the_directory() {
    let w = world();
    let gate = Gate(Mutex::new([Ok(grant())].into()));
    let docker = FakeDocker::default();
    let pulled = pull_role(&w.store, &gate, &docker).await;
    assert_eq!(pulled, Pulled::All(2));
    assert_eq!(pulled.next_in(), ASK_EVERY);
    assert_eq!(
        *docker.calls.lock().unwrap(),
        [
            "login AWS registry.example.com",
            "pull registry.example.com/a@sha256:aa",
            "pull registry.example.com/b@sha256:bb",
            "volumes lake-rustfs rustfs,gate",
            "up lake-rustfs rustfs,gate",
        ]
    );
    let placed = w.dir.path().join("modules/lake-rustfs/compose.yml");
    assert_eq!(std::fs::read_to_string(placed).unwrap(), "services: {}\n");
    none_left(&w);
}

#[tokio::test]
async fn a_module_whose_volumes_cannot_be_given_does_not_start() {
    let w = world();
    let gate = Gate(Mutex::new([Ok(grant())].into()));
    let docker = FakeDocker {
        fail_volumes: true,
        ..FakeDocker::default()
    };
    let pulled = pull_role(&w.store, &gate, &docker).await;
    assert!(matches!(&pulled, Pulled::Retry(e) if e.contains("lake-rustfs's volumes")));
    let calls = docker.calls.lock().unwrap().clone();
    assert!(!calls.iter().any(|c| c.starts_with("up ")), "{calls:?}");
    none_left(&w);
}

#[tokio::test]
async fn a_module_no_longer_handed_is_stopped_and_its_files_removed() {
    let w = world();
    let mut both = grant();
    let mut every = both.modules[0].clone();
    every.name = "observability".into();
    every.services = vec!["alloy".into()];
    both.modules.push(every);
    let gate = Gate(Mutex::new([Ok(both), Ok(grant())].into()));
    let docker = FakeDocker::default();
    assert_eq!(pull_role(&w.store, &gate, &docker).await, Pulled::All(2));
    assert!(w
        .dir
        .path()
        .join("modules/observability/compose.yml")
        .is_file());
    docker.calls.lock().unwrap().clear();
    assert_eq!(pull_role(&w.store, &gate, &docker).await, Pulled::All(2));
    let calls = docker.calls.lock().unwrap().clone();
    assert_eq!(calls.last().map(String::as_str), Some("down observability"));
    assert!(!calls.iter().any(|c| c == "down lake-rustfs"));
    assert!(!w.dir.path().join("modules/observability").exists());
    assert!(w
        .dir
        .path()
        .join("modules/lake-rustfs/compose.yml")
        .is_file());
    none_left(&w);
}

#[tokio::test]
async fn a_failed_pull_still_removes_the_directory_and_retries_soon() {
    let w = world();
    let gate = Gate(Mutex::new([Ok(grant())].into()));
    let docker = FakeDocker {
        fail_pull: true,
        ..FakeDocker::default()
    };
    let pulled = pull_role(&w.store, &gate, &docker).await;
    assert!(matches!(&pulled, Pulled::Retry(e) if e.contains("manifest unknown")));
    assert!(!format!("{pulled:?}").contains(PASSWORD));
    assert_eq!(pulled.next_in(), RETRY_AFTER);
    none_left(&w);
}

#[tokio::test]
async fn no_token_is_retried_in_two_minutes_and_another_role_in_six_hours() {
    let w = world();
    let docker = FakeDocker::default();
    let gate = Gate(Mutex::new(
        [
            Err(CallError::Unavailable(503).into()),
            Err(CallError::Rejected(403).into()),
        ]
        .into(),
    ));
    let no_token = pull_role(&w.store, &gate, &docker).await;
    assert_eq!(no_token.next_in(), Duration::from_secs(120));
    let other_role = pull_role(&w.store, &gate, &docker).await;
    assert_eq!(other_role, Pulled::NotForRole);
    assert_eq!(other_role.next_in(), Duration::from_secs(6 * 3600));
    assert!(docker.calls.lock().unwrap().is_empty(), "nothing pulled");
}

#[tokio::test]
async fn before_joining_nothing_is_asked_and_it_looks_again_in_seconds() {
    let dir = TempDir::new();
    let store = FileStore::open(dir.path()).unwrap();
    let gate = Gate(Mutex::new([Ok(grant())].into()));
    let docker = FakeDocker::default();
    let pulled = pull_role(&store, &gate, &docker).await;
    assert!(matches!(pulled, Pulled::NoCertificate(_)), "{pulled:?}");
    assert_eq!(pulled.next_in(), CERTIFICATE_WAIT);
    assert!(CERTIFICATE_WAIT <= Duration::from_secs(10));
    assert_eq!(gate.0.lock().unwrap().len(), 1, "the core was not asked");
    assert!(docker.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_pending_machine_asks_again_in_a_minute_then_starts_once_approved() {
    let w = world();
    let gate = Gate(Mutex::new([Err(NoGrant::Pending), Ok(grant())].into()));
    let docker = FakeDocker::default();
    let pending = pull_role(&w.store, &gate, &docker).await;
    assert_eq!(pending, Pulled::Pending);
    assert_eq!(pending.next_in(), PENDING_RETRY);
    assert!(PENDING_RETRY <= Duration::from_secs(60));
    assert!(docker.calls.lock().unwrap().is_empty());
    let approved = pull_role(&w.store, &gate, &docker).await;
    assert_eq!(approved, Pulled::All(2));
    assert!(docker
        .calls
        .lock()
        .unwrap()
        .contains(&"up lake-rustfs rustfs,gate".to_string()));
}

#[test]
fn a_403_is_pending_only_with_its_reason() {
    let pending = br#"{"error":"Only an approved machine...","reason":"pending"}"#;
    assert_eq!(grant_from(403, None, pending), Err(NoGrant::Pending));
    let refused = br#"{"error":"Only an approved machine..."}"#;
    assert_eq!(
        grant_from(403, None, refused),
        Err(NoGrant::Call(CallError::Rejected(403)))
    );
    assert_eq!(
        grant_from(403, None, b"not json"),
        Err(NoGrant::Call(CallError::Rejected(403)))
    );
    assert_eq!(
        grant_from(503, None, pending),
        Err(NoGrant::Call(CallError::Unavailable(503))),
        "only a 403 is pending"
    );
    assert_eq!(
        grant_from(200, None, b"{}"),
        Err(NoGrant::Call(CallError::Unavailable(200))),
        "an answer that cannot be read"
    );
    let body = serde_json::json!({
        "host": "registry.example.com", "username": "AWS", "password": PASSWORD,
        "expires_at": "2026-11-25T18:00:00Z", "images": [],
        "modules": [{ "name": "lake-rustfs", "version": "0.4.1", "services": ["rustfs"],
            "files": [{ "path": "compose/drives.sh", "sha256": "00",
                "content_base64": "", "executable": true }] }]
    });
    let grant = grant_from(200, None, body.to_string().as_bytes()).unwrap();
    assert!(grant.modules[0].files[0].executable);
}

#[test]
fn the_grants_debug_shows_no_password() {
    let shown = format!("{:?}", grant());
    assert!(!shown.contains(PASSWORD), "{shown}");
}

#[cfg(unix)]
#[tokio::test]
async fn the_cli_gives_the_password_on_its_input_only() {
    // A stand-in `docker` that writes its arguments and its input apart.
    let dir = TempDir::new();
    let script = dir.path().join("docker");
    let out = dir.path().join("out");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho \"$@\" > {0}.args\ncat > {0}.input\n",
            out.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cli = DockerCli {
        program: script,
        timeout: Duration::from_secs(10),
    };
    let config = dir.path().join("config");
    login_while_busy(&cli, &config).await;
    let args = std::fs::read_to_string(dir.path().join("out.args")).unwrap();
    let input = std::fs::read_to_string(dir.path().join("out.input")).unwrap();
    assert!(
        args.contains("--password-stdin registry.example.com"),
        "{args}"
    );
    assert!(args.contains("--config"), "{args}");
    assert!(!args.contains(PASSWORD), "never an argument");
    assert_eq!(input, PASSWORD);
}

/// Logs in with a stand-in written just before. Another test's thread that
/// forks while the script is open for writing holds that descriptor until
/// its child execs, and running the script meanwhile fails with `Text file
/// busy`: closing or renaming it first does not help, so the run is tried
/// again, which nothing in the script was yet done for.
#[cfg(unix)]
async fn login_while_busy(cli: &DockerCli, config: &Path) {
    for _ in 0..50 {
        match cli.login(config, &grant()).await {
            Err(e) if e.contains("os error 26") => {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            done => return done.unwrap(),
        }
    }
    panic!("the stand-in stayed busy");
}
