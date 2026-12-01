use std::collections::BTreeMap;
use std::sync::Mutex;

use super::*;
use crate::testing::TempDir;

/// A role's Compose configuration as `compose config --format json` gives
/// it: a worker with a bind mount, two named volumes and an anonymous one;
/// a service of another role; an external volume and one with options.
const CONFIG: &str = r#"{
  "services": {
    "worker": {"volumes": [
      {"type": "bind", "source": "/srv/etc", "target": "/etc/x"},
      {"type": "volume", "source": "data", "target": "/data"},
      {"type": "volume", "source": "spill", "target": "/spill"},
      {"type": "volume", "target": "/anonymous"},
      {"type": "volume", "source": "shared", "target": "/shared"},
      {"type": "volume", "source": "disk", "target": "/disk"}
    ]},
    "proxy": {"volumes": [{"type": "volume", "source": "spill", "target": "/s"}]},
    "other-role": {"volumes": [{"type": "volume", "source": "theirs", "target": "/t"}]}
  },
  "volumes": {
    "data": {"name": "m_data"},
    "spill": {"name": "m_spill"},
    "shared": {"name": "shared", "external": true},
    "disk": {"name": "m_disk", "driver_opts": {"type": "none", "device": "/srv/disk", "o": "bind"}},
    "theirs": {"name": "m_theirs"}
  }
}"#;

fn services(names: &[&str]) -> Vec<String> {
    names.iter().map(|s| (*s).to_string()).collect()
}

fn me() -> u32 {
    std::fs::metadata(TempDir::new().path()).unwrap().uid()
}

#[test]
fn the_role_services_named_volumes_are_read_once_from_compose() {
    let found = declared(CONFIG, &services(&["worker", "proxy"])).unwrap();
    let names: Vec<_> = found.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(
        names,
        ["m_data", "m_spill"],
        "no external, optioned or other role's"
    );
    assert_eq!(found[1].key, "spill");
    assert!(declared("[]", &services(&["worker"])).unwrap().is_empty());
    assert!(declared("not json", &services(&["worker"])).is_err());
}

#[test]
fn a_volume_already_the_uids_is_left() {
    let dir = TempDir::new();
    std::fs::write(dir.path().join("f"), "x").unwrap();
    assert_eq!(give(dir.path(), me()).unwrap(), Given::Already);
}

#[test]
fn a_volume_holding_data_of_another_owner_keeps_it() {
    let dir = TempDir::new();
    std::fs::write(dir.path().join("data"), "x").unwrap();
    let other = me() + 1;
    assert_eq!(give(dir.path(), other).unwrap(), Given::Kept);
    assert_eq!(std::fs::metadata(dir.path()).unwrap().uid(), me());
}

#[test]
fn an_empty_volume_of_another_owner_is_given_to_the_uid() {
    let dir = TempDir::new();
    let other = me() + 1;
    let given = give(dir.path(), other);
    if me() == 0 {
        assert_eq!(given.unwrap(), Given::Given);
        assert_eq!(std::fs::metadata(dir.path()).unwrap().uid(), other);
    } else {
        // Only root gives a folder away: the attempt is what is checked.
        assert!(given.unwrap_err().contains("set its owner"));
    }
}

/// Docker's volumes as folders under a test directory, and what it was asked.
struct FakeVolumes {
    root: TempDir,
    config: String,
    made: Mutex<BTreeMap<String, PathBuf>>,
    calls: Mutex<Vec<String>>,
}

impl FakeVolumes {
    fn new(config: &str) -> Self {
        Self {
            root: TempDir::new(),
            config: config.to_string(),
            made: Mutex::default(),
            calls: Mutex::default(),
        }
    }

    /// A volume already there, with a file in it.
    fn existing(&self, name: &str) -> PathBuf {
        let path = self.root.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("kept"), "data").unwrap();
        self.made.lock().unwrap().insert(name.into(), path.clone());
        path
    }
}

#[async_trait]
impl Volumes for FakeVolumes {
    async fn config(&self, module: &str, _: &Path) -> Result<String, String> {
        self.calls.lock().unwrap().push(format!("config {module}"));
        Ok(self.config.clone())
    }

    async fn mountpoint(&self, name: &str) -> Result<Option<PathBuf>, String> {
        Ok(self.made.lock().unwrap().get(name).cloned())
    }

    async fn create(&self, module: &str, volume: &Named) -> Result<PathBuf, String> {
        let path = self.root.path().join(&volume.name);
        std::fs::create_dir_all(&path).unwrap();
        self.calls
            .lock()
            .unwrap()
            .push(format!("create {module} {} {}", volume.key, volume.name));
        self.made
            .lock()
            .unwrap()
            .insert(volume.name.clone(), path.clone());
        Ok(path)
    }
}

#[tokio::test]
async fn a_missing_volume_is_made_for_the_module_and_one_with_data_is_kept() {
    let docker = FakeVolumes::new(CONFIG);
    let data = docker.existing("m_data");
    let other = me() + 1;
    let owned = own(
        &docker,
        "m",
        Path::new("/unused"),
        &services(&["worker"]),
        other,
    )
    .await;
    let calls = docker.calls.lock().unwrap().clone();
    assert_eq!(calls, ["config m", "create m spill m_spill"]);
    assert_eq!(
        std::fs::metadata(&data).unwrap().uid(),
        me(),
        "data kept as it was"
    );
    if me() == 0 {
        owned.unwrap();
        let spill = docker.root.path().join("m_spill");
        assert_eq!(std::fs::metadata(spill).unwrap().uid(), other);
    } else {
        assert!(owned.unwrap_err().contains("volume spill"));
    }
}

#[tokio::test]
async fn volumes_already_the_uids_are_left_on_every_round() {
    let docker = FakeVolumes::new(CONFIG);
    let services = services(&["worker"]);
    for _ in 0..2 {
        own(&docker, "m", Path::new("/unused"), &services, me())
            .await
            .unwrap();
    }
    let creates = docker
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|c| c.starts_with("create"))
        .count();
    assert_eq!(creates, 2, "each volume made once: data and spill");
}

#[tokio::test]
async fn a_root_module_is_left_to_docker() {
    let docker = FakeVolumes::new(CONFIG);
    own(
        &docker,
        "m",
        Path::new("/unused"),
        &services(&["worker"]),
        0,
    )
    .await
    .unwrap();
    assert!(docker.calls.lock().unwrap().is_empty());
}
