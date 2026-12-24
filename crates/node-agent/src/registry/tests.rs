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
    crash: bool,
    /// The running `rustfs` container's hosts file.
    hosts_file: Option<std::path::PathBuf>,
    /// The images already on the machine.
    present: Vec<String>,
    /// `up` and `recreate` fail with this, as [`DockerCli`] says it.
    fail_up: Option<String>,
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

    async fn has_image(&self, _config: &Path, image: &str) -> bool {
        self.present.iter().any(|p| p == image)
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
        self.fail_up.clone().map_or(Ok(()), Err)
    }

    async fn recreate(
        &self,
        config: &Path,
        module: &str,
        dir: &Path,
        services: &[String],
    ) -> Result<(), String> {
        assert!(dir.join("compose.yml").is_file(), "its files first");
        self.seen(config, format!("recreate {module} {}", services.join(",")));
        self.fail_up.clone().map_or(Ok(()), Err)
    }

    async fn states(
        &self,
        module: &str,
        _dir: &Path,
        services: &[String],
    ) -> Result<Vec<crate::rollout::Container>, String> {
        let state = if self.crash { "restarting" } else { "running" };
        Ok(services
            .iter()
            .map(|s| crate::rollout::Container {
                name: format!("{module}-{s}-1"),
                service: s.clone(),
                state: state.into(),
                health: String::new(),
                exit_code: 0,
            })
            .collect())
    }

    async fn hosts_files(
        &self,
        _module: &str,
    ) -> Result<Vec<(String, std::path::PathBuf)>, String> {
        Ok(self
            .hosts_file
            .iter()
            .map(|f| ("rustfs".to_string(), f.clone()))
            .collect())
    }

    async fn logs(&self, container: &str) -> Result<String, String> {
        Ok(format!(
            "{container} starting\nFATAL: cannot open its data, secret_key=abc\n"
        ))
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
        revision: None,
        installed: Some(vec!["lake-rustfs".into(), "observability".into()]),
        withheld: Vec::new(),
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
            "recreate lake-rustfs rustfs,gate",
        ]
    );
    let placed = w.dir.path().join("modules/lake-rustfs/compose.yml");
    assert_eq!(std::fs::read_to_string(placed).unwrap(), "services: {}\n");
    none_left(&w);
}

/// A registry with no login (sdk decision 0033: anonymous, or one that
/// knows the machine by its certificate), at a port: no `docker login`,
/// the images pulled as they are named.
#[tokio::test]
async fn a_registry_with_no_login_is_pulled_from_without_logging_in() {
    let w = world();
    let mut open = grant();
    open.host = "registry.example.org:5000".into();
    open.username = String::new();
    open.password = String::new();
    open.images = vec!["registry.example.org:5000/qd/a@sha256:aa".into()];
    let gate = Gate(Mutex::new([Ok(open)].into()));
    let docker = FakeDocker::default();
    assert_eq!(pull_role(&w.store, &gate, &docker).await, Pulled::All(1));
    let calls = docker.calls.lock().unwrap().clone();
    assert!(!calls.iter().any(|c| c.starts_with("login")), "{calls:?}");
    assert_eq!(calls[0], "pull registry.example.org:5000/qd/a@sha256:aa");
    none_left(&w);
}

/// After the release origin moved (sdk decision 0032) the token is the new
/// registry's: an image of the old one already here is kept, not pulled;
/// one missing says where it is.
#[tokio::test]
async fn an_image_already_here_is_not_pulled_again_whatever_its_registry() {
    let w = world();
    let mut moved = grant();
    moved.host = "new-registry.example.com".into();
    let gate = Gate(Mutex::new([Ok(moved.clone()), Ok(moved)].into()));
    let docker = FakeDocker {
        present: vec![
            "registry.example.com/a@sha256:aa".into(),
            "registry.example.com/b@sha256:bb".into(),
        ],
        ..FakeDocker::default()
    };
    assert_eq!(pull_role(&w.store, &gate, &docker).await, Pulled::All(2));
    let calls = docker.calls.lock().unwrap().clone();
    assert!(!calls.iter().any(|c| c.starts_with("pull ")), "{calls:?}");
    assert!(calls.iter().any(|c| c.starts_with("recreate lake-rustfs")));
    // A machine without them (joined after the move): the pull fails and
    // says the image is a previous origin's.
    let docker = FakeDocker {
        fail_pull: true,
        ..FakeDocker::default()
    };
    let pulled = pull_role(&w.store, &gate, &docker).await;
    assert!(
        matches!(&pulled, Pulled::Retry(e) if e.contains("a previous release origin's")),
        "{pulled:?}"
    );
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
    assert!(
        !calls
            .iter()
            .any(|c| c.starts_with("up ") || c.starts_with("recreate ")),
        "{calls:?}"
    );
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
        .contains(&"recreate lake-rustfs rustfs,gate".to_string()));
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

#[tokio::test]
async fn a_module_is_recreated_only_when_its_files_changed() {
    let w = world();
    let mut changed = grant();
    changed.modules[0].files = vec![role_file("compose.yml", b"services: {x: {}}\n")];
    let gate = Gate(Mutex::new([Ok(grant()), Ok(grant()), Ok(changed)].into()));
    let docker = FakeDocker::default();
    let ups = |docker: &FakeDocker| -> Vec<String> {
        let calls = std::mem::take(&mut *docker.calls.lock().unwrap());
        calls
            .into_iter()
            .filter(|c| c.starts_with("up ") || c.starts_with("recreate "))
            .collect()
    };
    pull_role(&w.store, &gate, &docker).await;
    assert_eq!(
        ups(&docker),
        ["recreate lake-rustfs rustfs,gate"],
        "nothing kept yet"
    );
    pull_role(&w.store, &gate, &docker).await;
    assert_eq!(
        ups(&docker),
        ["up lake-rustfs rustfs,gate"],
        "the same files"
    );
    pull_role(&w.store, &gate, &docker).await;
    assert_eq!(
        ups(&docker),
        ["recreate lake-rustfs rustfs,gate"],
        "a file changed"
    );
}

/// The registry and the role's state: revisions given in turn, reports kept.
#[derive(Default)]
struct Core {
    grants: Mutex<VecDeque<Result<RegistryGrant, NoGrant>>>,
    revisions: Mutex<VecDeque<Result<Option<String>, CallError>>>,
    /// The other machines each answer names (none left: not said).
    machines: Mutex<VecDeque<Vec<crate::role_hosts::Host>>>,
    reports: Mutex<Vec<serde_json::Value>>,
}

#[async_trait]
impl RegistryGate for Core {
    async fn registry(&self, _: &Credentials, _: &str) -> Result<RegistryGrant, NoGrant> {
        let next = self.grants.lock().unwrap().pop_front();
        next.unwrap_or(Err(CallError::Unavailable(503).into()))
    }
}

#[async_trait]
impl crate::rollout::RoleStateGate for Core {
    async fn revision(&self, _: &Credentials, _: &str) -> Result<Option<String>, CallError> {
        let next = self.revisions.lock().unwrap().pop_front();
        next.unwrap_or(Err(CallError::Unavailable(503)))
    }
    async fn wanted(
        &self,
        identity: &Credentials,
        ca: &str,
    ) -> Result<crate::rollout::Wanted, CallError> {
        let revision = self.revision(identity, ca).await?;
        let machines = self.machines.lock().unwrap().pop_front();
        Ok(crate::rollout::Wanted {
            revision,
            machines,
            node: None,
            lake: None,
            revoked: None,
            revoked_before: None,
            renew: None,
        })
    }
    async fn report(
        &self,
        _: &Credentials,
        _: &str,
        body: &serde_json::Value,
    ) -> Result<(), CallError> {
        self.reports.lock().unwrap().push(body.clone());
        Ok(())
    }
}

#[tokio::test]
async fn a_new_revision_is_taken_within_the_minute_and_reported() {
    let w = world();
    let with = |r: &str| RegistryGrant {
        revision: Some(r.into()),
        ..grant()
    };
    let core = Core::default();
    *core.grants.lock().unwrap() = [Ok(with("r1")), Ok(with("r2"))].into();
    *core.revisions.lock().unwrap() = [
        Ok(Some("r1".into())),
        Ok(Some("r1".into())),
        Ok(Some("r2".into())),
    ]
    .into();
    let docker = FakeDocker::default();
    let modules = w.dir.path().join("modules");
    let mut f = crate::rollout::Follower::new();
    let minute = Duration::from_secs(60);
    assert_eq!(
        f.minute(&w.store, &core, &docker, &modules, Duration::ZERO)
            .await,
        Some(Pulled::All(2))
    );
    assert_eq!(
        f.minute(&w.store, &core, &docker, &modules, minute).await,
        None,
        "the same revision"
    );
    assert_eq!(
        f.minute(&w.store, &core, &docker, &modules, minute).await,
        Some(Pulled::All(2)),
        "changed"
    );
    let reports = core.reports.lock().unwrap().clone();
    let revisions: Vec<&str> = reports
        .iter()
        .map(|r| r["revision"].as_str().unwrap())
        .collect();
    assert_eq!(revisions, ["r1", "r1", "r2"]);
    assert_eq!(reports[2]["modules"][0]["state"], "healthy");
    // A core that does not know the route: no report, the round of hours.
    let old = Core::default();
    *old.grants.lock().unwrap() = [Ok(grant())].into();
    *old.revisions.lock().unwrap() =
        [Err(CallError::Rejected(404)), Err(CallError::Rejected(404))].into();
    let mut f = crate::rollout::Follower::new();
    assert!(f
        .minute(&w.store, &old, &docker, &modules, Duration::ZERO)
        .await
        .is_some());
    assert!(f
        .minute(&w.store, &old, &docker, &modules, minute)
        .await
        .is_none());
    assert!(old.reports.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_round_with_no_grant_still_reports_what_the_machine_runs() {
    // A core just restarted has no registry token until the update agent
    // tells it (503): the machine runs the revision it took, and says so
    // every minute (the lake's status rides in that report).
    let w = world();
    let core = Core::default();
    *core.grants.lock().unwrap() = [
        Ok(RegistryGrant {
            revision: Some("r1".into()),
            ..grant()
        }),
        Err(NoGrant::Call(CallError::Unavailable(503))),
        Err(NoGrant::Call(CallError::Unavailable(503))),
    ]
    .into();
    *core.revisions.lock().unwrap() = [
        Ok(Some("r1".into())),
        Ok(Some("r2".into())),
        Ok(Some("r2".into())),
    ]
    .into();
    let docker = FakeDocker::default();
    let modules = w.dir.path().join("modules");
    let mut f = crate::rollout::Follower::new();
    let minute = Duration::from_secs(60);
    f.minute(&w.store, &core, &docker, &modules, Duration::ZERO)
        .await;
    assert!(matches!(
        f.minute(&w.store, &core, &docker, &modules, minute).await,
        Some(Pulled::Retry(_))
    ));
    let reports = core.reports.lock().unwrap().clone();
    let revisions: Vec<&str> = reports
        .iter()
        .map(|r| r["revision"].as_str().unwrap())
        .collect();
    assert_eq!(revisions, ["r1", "r1"], "still the one it runs");
    assert_eq!(reports[1]["modules"][0]["state"], "healthy");
}

#[tokio::test]
async fn going_back_after_a_failed_revision_is_taken_at_once() {
    let w = world();
    let with = |r: &str| RegistryGrant {
        revision: Some(r.into()),
        ..grant()
    };
    let core = Core::default();
    *core.grants.lock().unwrap() = [Ok(with("r1")), Ok(with("r2")), Ok(with("r1"))].into();
    *core.revisions.lock().unwrap() = [
        Ok(Some("r1".into())),
        Ok(Some("r2".into())),
        Ok(Some("r2".into())),
        Ok(Some("r1".into())),
    ]
    .into();
    let ok = FakeDocker::default();
    let failing = FakeDocker {
        fail_pull: true,
        ..FakeDocker::default()
    };
    let modules = w.dir.path().join("modules");
    let mut f = crate::rollout::Follower::new();
    let minute = Duration::from_secs(60);
    assert_eq!(
        f.minute(&w.store, &core, &ok, &modules, Duration::ZERO)
            .await,
        Some(Pulled::All(2))
    );
    assert!(matches!(
        f.minute(&w.store, &core, &failing, &modules, minute).await,
        Some(Pulled::Retry(_))
    ));
    assert_eq!(
        f.minute(&w.store, &core, &failing, &modules, minute).await,
        None,
        "a failed revision waits for its retry"
    );
    assert_eq!(
        f.minute(&w.store, &core, &ok, &modules, minute).await,
        Some(Pulled::All(2)),
        "back to the one applied before: taken at once"
    );
}

#[tokio::test]
async fn a_crashing_module_is_reported_unhealthy() {
    let w = world();
    let core = Core::default();
    *core.grants.lock().unwrap() = [Ok(RegistryGrant {
        revision: Some("r1".into()),
        ..grant()
    })]
    .into();
    *core.revisions.lock().unwrap() = [Ok(Some("r1".into()))].into();
    let docker = FakeDocker {
        crash: true,
        ..FakeDocker::default()
    };
    let mut f = crate::rollout::Follower::new();
    let modules = w.dir.path().join("modules");
    f.minute(&w.store, &core, &docker, &modules, Duration::ZERO)
        .await;
    let reports = core.reports.lock().unwrap().clone();
    assert_eq!(reports[0]["modules"][0]["state"], "unhealthy");
    assert_eq!(
        reports[0]["modules"][0]["detail"],
        "rustfs is restarting; gate is restarting"
    );
    // Gap 8: each failing container's last lines, masked.
    let logs = reports[0]["modules"][0]["logs"].as_str().unwrap();
    assert!(
        logs.starts_with(
            "Last lines of lake-rustfs-rustfs-1 (restarting):\nlake-rustfs-rustfs-1 starting\n"
        ),
        "{logs}"
    );
    assert!(logs.contains("\n\nLast lines of lake-rustfs-gate-1 (restarting):\n"));
    assert!(
        logs.contains("secret_key=[redacted]") && !logs.contains("abc"),
        "{logs}"
    );
}

#[tokio::test]
async fn a_machine_joined_elsewhere_is_taken_within_the_minute() {
    let w = world();
    let host = |name: &str, address: &str| crate::role_hosts::Host {
        names: vec![name.into()],
        address: address.into(),
    };
    let one = vec![host("trino-worker", "10.0.0.2")];
    let two = vec![
        host("trino-worker", "10.0.0.2"),
        host("trino-worker-2", "10.0.0.3"),
    ];
    let compose = b"services:\n  rustfs: { image: r }\n  \
        gate: { image: g, network_mode: \"service:rustfs\" }\n";
    let with = |machines: &Vec<crate::role_hosts::Host>| {
        let mut g = RegistryGrant {
            revision: Some("r1".into()),
            machines: machines.clone(),
            ..grant()
        };
        g.modules[0].files = vec![role_file("compose.yml", compose)];
        g
    };
    let core = Core::default();
    *core.grants.lock().unwrap() = [Ok(with(&one)), Ok(with(&two))].into();
    *core.revisions.lock().unwrap() = [
        Ok(Some("r1".into())),
        Ok(Some("r1".into())),
        Ok(Some("r1".into())),
        Ok(Some("r1".into())),
    ]
    .into();
    *core.machines.lock().unwrap() = [one.clone(), one.clone(), two.clone(), two.clone()].into();
    // The running rustfs container's hosts file, as Docker wrote it at
    // creation with the first machines.
    let hosts_file = w.dir.path().join("rustfs-hosts");
    std::fs::write(
        &hosts_file,
        "127.0.0.1\tlocalhost\n10.0.0.2\ttrino-worker\n172.18.0.4\tabc\n",
    )
    .unwrap();
    let docker = FakeDocker {
        hosts_file: Some(hosts_file.clone()),
        ..FakeDocker::default()
    };
    let modules = w.dir.path().join("modules");
    let mut f = crate::rollout::Follower::new();
    let minute = Duration::from_secs(60);
    assert_eq!(
        f.minute(&w.store, &core, &docker, &modules, Duration::ZERO)
            .await,
        Some(Pulled::All(2))
    );
    assert_eq!(
        f.minute(&w.store, &core, &docker, &modules, minute).await,
        None,
        "the same machines"
    );
    let untouched = std::fs::read_to_string(&hosts_file).unwrap();
    assert!(
        !untouched.contains("Government Data"),
        "resolved already: {untouched}"
    );
    let calls_before = docker.calls.lock().unwrap().len();
    assert_eq!(
        f.minute(&w.store, &core, &docker, &modules, minute).await,
        Some(Pulled::All(2)),
        "trino-worker-2 joined: its name is written"
    );
    // Load test finding 7: nothing recreated, the name in place.
    let calls = docker.calls.lock().unwrap()[calls_before..].to_vec();
    assert!(
        calls.contains(&"up lake-rustfs rustfs,gate".to_string())
            && !calls.iter().any(|c| c.starts_with("recreate")),
        "{calls:?}"
    );
    let live = std::fs::read_to_string(&hosts_file).unwrap();
    assert!(
        live.contains("10.0.0.3\ttrino-worker-2\n") && live.starts_with("127.0.0.1\tlocalhost\n"),
        "{live}"
    );
    assert!(
        std::fs::read_to_string(modules.join("lake-rustfs/hosts.yml"))
            .unwrap()
            .contains("trino-worker-2:10.0.0.3")
    );
    assert_eq!(
        f.minute(&w.store, &core, &docker, &modules, minute).await,
        None,
        "and then nothing more"
    );
    // Docker started the container again: its file rebuilt from creation;
    // the next minute writes the names again.
    std::fs::write(&hosts_file, &untouched).unwrap();
    f.minute(&w.store, &core, &docker, &modules, minute).await;
    assert!(std::fs::read_to_string(&hosts_file)
        .unwrap()
        .contains("trino-worker-2"));
}

fn with_secrets(pairs: &[(&str, &str)]) -> RegistryGrant {
    let mut g = grant();
    g.modules[0].secrets = serde_json::from_value(serde_json::json!(pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect::<std::collections::BTreeMap<_, _>>()))
    .unwrap();
    g
}

#[tokio::test]
async fn an_answer_without_secrets_keeps_them_and_the_services_running() {
    let w = world();
    let secrets = w.dir.path().join("modules/lake-rustfs/secrets");
    let mut gone = grant();
    gone.modules.clear();
    gone.images.clear();
    // Removed from the installation: the core's list no longer names it.
    gone.installed = Some(vec!["observability".into()]);
    let gate = Gate(Mutex::new(
        [
            Ok(with_secrets(&[("lake-key", "k1")])),
            // The core restarted: it holds no secrets for a while.
            Ok(with_secrets(&[])),
            Ok(with_secrets(&[("lake-key", "k2")])),
            Ok(gone),
        ]
        .into(),
    ));
    let docker = FakeDocker::default();
    let ups = |docker: &FakeDocker| -> Vec<String> {
        let calls = std::mem::take(&mut *docker.calls.lock().unwrap());
        calls
            .into_iter()
            .filter(|c| {
                ["up ", "recreate ", "down "]
                    .iter()
                    .any(|p| c.starts_with(p))
            })
            .collect()
    };
    assert_eq!(pull_role(&w.store, &gate, &docker).await, Pulled::All(2));
    assert_eq!(ups(&docker), ["recreate lake-rustfs rustfs,gate"]);
    assert_eq!(pull_role(&w.store, &gate, &docker).await, Pulled::All(2));
    assert_eq!(
        ups(&docker),
        ["up lake-rustfs rustfs,gate"],
        "kept: nothing recreated"
    );
    assert_eq!(
        std::fs::read_to_string(secrets.join("lake-key")).unwrap(),
        "k1"
    );
    assert_eq!(pull_role(&w.store, &gate, &docker).await, Pulled::All(2));
    assert_eq!(
        ups(&docker),
        ["recreate lake-rustfs rustfs,gate"],
        "rotated: recreated with the new value"
    );
    assert_eq!(
        std::fs::read_to_string(secrets.join("lake-key")).unwrap(),
        "k2"
    );
    pull_role(&w.store, &gate, &docker).await;
    assert_eq!(ups(&docker), ["down lake-rustfs"]);
    assert!(
        !w.dir.path().join("modules/lake-rustfs").exists(),
        "a module no longer handed goes with its secrets"
    );
}

#[tokio::test]
async fn what_docker_said_when_a_module_failed_is_reported_after_its_containers_lines() {
    let w = world();
    let core = Core::default();
    *core.grants.lock().unwrap() = [Ok(RegistryGrant {
        revision: Some("r1".into()),
        ..grant()
    })]
    .into();
    *core.revisions.lock().unwrap() = [Ok(Some("r1".into()))].into();
    let docker = FakeDocker {
        fail_up: Some(
            "docker compose up --force-recreate failed (exit 1)\n\
             Container lake-rustfs-gate-1 Error\n\
             dependency failed to start: container lake-rustfs-gate-1 is unhealthy"
                .into(),
        ),
        ..FakeDocker::default()
    };
    let mut f = crate::rollout::Follower::new();
    let modules = w.dir.path().join("modules");
    let pulled = f
        .minute(&w.store, &core, &docker, &modules, Duration::ZERO)
        .await;
    assert_eq!(
        pulled,
        Some(Pulled::Retry(
            "start lake-rustfs's services: docker compose up --force-recreate failed (exit 1)"
                .into()
        ))
    );
    let reports = core.reports.lock().unwrap().clone();
    let module = &reports[0]["modules"][0];
    assert_eq!(module["state"], "unhealthy");
    assert_eq!(
        module["detail"],
        "docker compose up --force-recreate failed (exit 1)"
    );
    let logs = module["logs"].as_str().unwrap();
    assert!(
        logs.ends_with(
            "Docker said (docker compose up --force-recreate failed (exit 1)):\n\
             Container lake-rustfs-gate-1 Error\n\
             dependency failed to start: container lake-rustfs-gate-1 is unhealthy"
        ),
        "{logs}"
    );
}

#[test]
fn a_docker_failure_s_first_line_and_what_it_said_are_apart() {
    assert_eq!(
        headline("docker pull failed (exit 1)\nboom"),
        "docker pull failed (exit 1)"
    );
    assert_eq!(
        docker_said("docker pull failed (exit 1)\nboom"),
        Some("boom")
    );
    assert_eq!(docker_said("docker pull failed (exit 1)"), None);
    assert_eq!(headline(""), "");
}

/// A stand-in `docker` that writes `stderr` and exits 1 (see
/// [`login_while_busy`] for the retries).
#[cfg(unix)]
async fn failing_cli(dir: &Path, stderr: &str) -> String {
    let script = dir.join("docker");
    let said = dir.join("said");
    std::fs::write(&said, stderr).unwrap();
    std::fs::write(
        &script,
        format!("#!/bin/sh\ncat {} >&2\nexit 1\n", said.display()),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cli = DockerCli {
        program: script,
        timeout: Duration::from_secs(10),
    };
    let config = dir.join("config");
    std::fs::create_dir_all(&config).unwrap();
    let module = dir.join("modules/query-trino");
    std::fs::create_dir_all(&module).unwrap();
    for _ in 0..50 {
        match cli
            .recreate(&config, "query-trino", &module, &["lake-proxy".into()])
            .await
        {
            Err(e) if e.contains("os error 26") => {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Err(e) => return e,
            Ok(()) => panic!("the stand-in fails"),
        }
    }
    panic!("the stand-in stayed busy");
}

#[cfg(unix)]
#[tokio::test]
async fn a_failed_compose_keeps_its_last_lines_masked_and_bounded() {
    let dir = TempDir::new();
    let mut noise = String::new();
    for i in 0..400 {
        noise.push_str(&format!("Container query-trino-worker-1 Waiting {i}\n"));
    }
    noise.push_str(
        "Error response from daemon: pull https://user:hunter2@registry.example.com/v2/x\n\
         secret_key=abc123 lake proxy refused\n\
         dependency failed to start: container query-trino-lake-proxy-1 exited (1)\n",
    );
    let e = failing_cli(dir.path(), &noise).await;
    assert_eq!(
        headline(&e),
        "docker compose up --force-recreate failed (exit 1)",
        "{e}"
    );
    let said = docker_said(&e).unwrap();
    assert!(
        said.ends_with("dependency failed to start: container query-trino-lake-proxy-1 exited (1)"),
        "{said}"
    );
    assert!(
        !said.contains("hunter2") && !said.contains("abc123"),
        "{said}"
    );
    assert!(
        said.len() <= super::cli::STDERR_TAIL_BYTES,
        "{}",
        said.len()
    );
    assert!(!said.contains("Waiting 0\n"), "only the last lines");
}

/// 2026-12-24: the lake role was not told (its package lacked a folder its
/// `compose.yml` mounts); the core handed the lake machine nothing of
/// lake-rustfs and qd-node removed it. A module the core does not say is
/// gone is kept running.
#[tokio::test]
async fn a_module_handed_nothing_is_kept_unless_the_core_says_it_is_gone() {
    let w = world();
    let dir = w.dir.path().join("modules/lake-rustfs");
    let without = |installed: Option<Vec<&str>>, withheld: &[&str]| {
        let mut g = grant();
        g.modules.clear();
        g.images.clear();
        g.installed = installed.map(|v| v.into_iter().map(String::from).collect());
        g.withheld = withheld.iter().map(|s| (*s).to_string()).collect();
        g
    };
    let gate = Gate(Mutex::new(
        [
            Ok(grant()),
            // Its role not told: withheld.
            Ok(without(
                Some(vec!["lake-rustfs", "observability"]),
                &["lake-rustfs"],
            )),
            // A core that does not say which modules are installed.
            Ok(without(None, &[])),
            // A core that names none yet.
            Ok(without(Some(vec![]), &[])),
            // Installed, its role no longer declared: it goes.
            Ok(without(Some(vec!["lake-rustfs", "observability"]), &[])),
        ]
        .into(),
    ));
    let docker = FakeDocker::default();
    let downs = |docker: &FakeDocker| -> Vec<String> {
        let calls = std::mem::take(&mut *docker.calls.lock().unwrap());
        calls
            .into_iter()
            .filter(|c| c.starts_with("down "))
            .collect()
    };
    pull_role(&w.store, &gate, &docker).await;
    assert!(dir.join("compose.yml").is_file());
    for why in ["withheld", "no installed list", "an empty list"] {
        downs(&docker);
        pull_role(&w.store, &gate, &docker).await;
        assert!(downs(&docker).is_empty(), "{why}: not stopped");
        assert!(dir.join("compose.yml").is_file(), "{why}: its files kept");
    }
    pull_role(&w.store, &gate, &docker).await;
    assert_eq!(downs(&docker), ["down lake-rustfs"]);
    assert!(!dir.exists(), "a role no longer declared: removed");
}

#[test]
fn gone_says_why_a_module_goes_or_stays() {
    let mut g = grant();
    assert_eq!(gone(&g, "docs"), Gone::Removed);
    assert_eq!(gone(&g, "observability"), Gone::RoleDropped);
    g.withheld = vec!["observability".into()];
    assert!(matches!(gone(&g, "observability"), Gone::Kept(_)));
    g.installed = None;
    assert!(matches!(gone(&g, "docs"), Gone::Kept(_)));
}
