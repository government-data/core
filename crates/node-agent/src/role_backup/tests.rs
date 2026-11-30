use std::sync::{Arc, Mutex};

use super::archive::tests::tar;
use super::*;
use crate::testing::TempDir;

/// A Compose project that runs nothing: what it was asked, in order, and a
/// dump of `archive`'s bytes.
#[derive(Clone)]
pub(crate) struct FakeProject {
    calls: Arc<Mutex<Vec<String>>>,
    archive: Vec<u8>,
}

impl FakeProject {
    pub(crate) fn new() -> Self {
        Self {
            calls: Arc::default(),
            archive: tar(&[("data/a", b"one"), ("data/b", b"two")]),
        }
    }

    pub(crate) fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn log(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
}

#[async_trait]
impl Project for FakeProject {
    async fn running(&self, module: &str) -> Result<Vec<String>, String> {
        self.log(format!("running {module}"));
        Ok(vec!["rustfs".into(), "gate".into()])
    }

    async fn stop(&self, _: &str, services: &[String]) -> Result<(), String> {
        self.log(format!("stop {}", services.join(",")));
        Ok(())
    }

    async fn start(&self, _: &str, services: &[String]) -> Result<(), String> {
        self.log(format!("start {}", services.join(",")));
        Ok(())
    }

    async fn copy_out(
        &self,
        _: &str,
        service: &str,
        path: &str,
        file: &Path,
    ) -> Result<(), String> {
        self.log(format!("cp {service}:{path}"));
        std::fs::write(file, &self.archive).map_err(|e| e.to_string())
    }

    async fn copy_in(&self, _: &str, service: &str, target: &str, _: &Path) -> Result<(), String> {
        self.log(format!("cp in {service}:{target}"));
        Ok(())
    }

    async fn mounts(&self, _: &str, service: &str) -> Result<Vec<Mount>, String> {
        Ok(match service {
            "rustfs" => vec![
                Mount {
                    destination: "/data".into(),
                    source: "/var/lib/docker/volumes/lake-rustfs_rustfs-data/_data".into(),
                },
                Mount {
                    destination: "/database".into(),
                    source: "/elsewhere".into(),
                },
            ],
            _ => vec![],
        })
    }
}

pub(crate) struct FakeDisk {
    free: u64,
    used: u64,
}

impl Disk for FakeDisk {
    fn free(&self, _: &Path) -> Result<u64, String> {
        Ok(self.free)
    }

    fn used(&self, sources: &[PathBuf]) -> Result<u64, String> {
        let other = sources.iter().any(|s| s.ends_with("elsewhere"));
        assert!(
            !sources.is_empty() && !other,
            "only /data's mounts: {sources:?}"
        );
        Ok(self.used)
    }
}

pub(crate) const ROOMY: FakeDisk = FakeDisk {
    free: 1 << 30,
    used: 1 << 20,
};

pub(crate) fn asked(id: &str) -> Asked {
    Asked {
        module: "lake-rustfs".into(),
        id: id.into(),
        volumes: vec![AskedVolume {
            service: "rustfs".into(),
            path: "/data".into(),
            volume: "rustfs-data".into(),
        }],
    }
}

fn checked(outcome: &Outcome) -> &[Dumped] {
    match outcome {
        Outcome::Checked(v) => v,
        Outcome::Failed(e) => panic!("failed: {e}"),
    }
}

fn failed(outcome: Outcome) -> String {
    match outcome {
        Outcome::Failed(e) => e,
        Outcome::Checked(_) => panic!("checked"),
    }
}

#[tokio::test]
async fn the_volume_is_dumped_stopped_checked_and_the_services_started_again() {
    let (root, project) = (TempDir::new(), FakeProject::new());
    let outcome = dump(&project, &ROOMY, root.path(), &asked("one")).await;
    let volumes = checked(&outcome);
    assert_eq!(volumes.len(), 1);
    assert_eq!(volumes[0].volume, "rustfs-data");
    assert_eq!(volumes[0].bytes, project.archive.len() as u64);
    assert_eq!(volumes[0].sha256.len(), 64);
    assert_eq!(
        project.calls(),
        [
            "running lake-rustfs",
            "stop rustfs,gate",
            "cp rustfs:/data",
            "start rustfs,gate"
        ]
    );
    let dir = root.path().join("lake-rustfs/one");
    assert_eq!(
        std::fs::read(dir.join("rustfs-data.tar")).unwrap(),
        project.archive
    );
    assert_eq!(read_checked(&dir).unwrap(), volumes);
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(root.path().join("lake-rustfs"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);

    // Asked again with the same id: the same answer, nothing stopped.
    let again = dump(&project, &ROOMY, root.path(), &asked("one")).await;
    assert_eq!(again, outcome);
    assert_eq!(project.calls().len(), 4);
}

#[tokio::test]
async fn only_the_newest_checked_dump_is_kept() {
    let (root, project) = (TempDir::new(), FakeProject::new());
    checked(&dump(&project, &ROOMY, root.path(), &asked("one")).await);
    checked(&dump(&project, &ROOMY, root.path(), &asked("two")).await);
    let module = root.path().join("lake-rustfs");
    assert!(!module.join("one").exists(), "the older one removed");
    assert!(module.join("two").join("rustfs-data.tar").is_file());

    // A failed one leaves the last checked one as it was.
    let short = FakeProject {
        archive: project.archive[..600].to_vec(),
        ..FakeProject::new()
    };
    let why = failed(dump(&short, &ROOMY, root.path(), &asked("three")).await);
    assert!(why.contains("the dump of rustfs-data"), "{why}");
    assert!(!why.contains('/'), "no path in the report: {why}");
    assert_eq!(short.calls().last().unwrap(), "start rustfs,gate");
    assert!(module.join("two").join(CHECKED).is_file());
    assert!(!module.join("three").exists() && !module.join("three.new").exists());
    // Asked again, the failure is the answer: nothing stopped twice.
    let again = failed(dump(&short, &ROOMY, root.path(), &asked("three")).await);
    assert_eq!(again, why);
    assert_eq!(short.calls().len(), 4);
}

#[tokio::test]
async fn not_enough_free_space_stops_nothing() {
    let (root, project) = (TempDir::new(), FakeProject::new());
    let tight = FakeDisk {
        free: 1_050,
        used: 1_000,
    };
    let why = failed(dump(&project, &tight, root.path(), &asked("one")).await);
    assert!(why.contains("not enough free space"), "{why}");
    assert!(why.contains("1100 bytes needed"), "{why}");
    assert!(project.calls().is_empty(), "{:?}", project.calls());
}

#[tokio::test]
async fn a_volume_not_mounted_or_a_bad_request_stops_nothing() {
    let (root, project) = (TempDir::new(), FakeProject::new());
    let mut gate = asked("one");
    gate.volumes[0].service = "gate".into();
    let why = failed(dump(&project, &ROOMY, root.path(), &gate).await);
    assert!(why.contains("not mounted"), "{why}");
    for bad in ["../x", "", ".hidden", "one.new", STATE] {
        let why = failed(dump(&project, &ROOMY, root.path(), &asked(bad)).await);
        assert!(why.contains("not a role backup's request"), "{bad}: {why}");
    }
    assert!(project.calls().is_empty());
}

#[tokio::test]
async fn a_dump_interrupted_by_a_crash_starts_the_services_and_is_done_again() {
    let (root, project) = (TempDir::new(), FakeProject::new());
    let module = root.path().join("lake-rustfs");
    std::fs::create_dir_all(module.join("one.new")).unwrap();
    std::fs::write(module.join("one.new/rustfs-data.tar"), b"half").unwrap();
    let state = State::Dumping {
        id: "one".into(),
        stopped: vec!["rustfs".into()],
    };
    write_state(&module, &state).unwrap();

    recover(&project, root.path()).await;
    assert_eq!(project.calls(), ["start rustfs"]);
    assert!(!module.join("one.new").exists());
    recover(&project, root.path()).await;
    assert_eq!(project.calls().len(), 1, "recovered once");

    checked(&dump(&project, &ROOMY, root.path(), &asked("one")).await);
    assert_eq!(
        project.calls()[1..3],
        ["running lake-rustfs", "stop rustfs,gate"]
    );
}

#[test]
fn the_mounts_at_a_path_or_under_it() {
    let m = |d: &str| Mount {
        destination: d.into(),
        source: PathBuf::from("/s").join(d.trim_start_matches('/')),
    };
    let all = [m("/data"), m("/data/1"), m("/data2"), m("/other")];
    let found: Vec<_> = under(&all, "/data/")
        .into_iter()
        .map(|m| m.destination.as_str())
        .collect();
    assert_eq!(found, ["/data", "/data/1"]);
}
