use async_trait::async_trait;

use super::*;
use crate::role_backup::tests::{asked, FakeProject, ROOMY};
use crate::role_backup::{dump, Outcome};
use crate::testing::TempDir;

/// The fake project with its `/data` on real folders: the volume and a
/// drive mounted inside it.
struct OnDisk {
    inner: FakeProject,
    volume: PathBuf,
    drive: PathBuf,
}

#[async_trait]
impl Project for OnDisk {
    async fn running(&self, m: &str) -> Result<Vec<String>, String> {
        self.inner.running(m).await
    }
    async fn stop(&self, m: &str, s: &[String]) -> Result<(), String> {
        self.inner.stop(m, s).await
    }
    async fn start(&self, m: &str, s: &[String]) -> Result<(), String> {
        self.inner.start(m, s).await
    }
    async fn copy_out(&self, m: &str, s: &str, p: &str, f: &Path) -> Result<(), String> {
        self.inner.copy_out(m, s, p, f).await
    }
    async fn copy_in(&self, m: &str, s: &str, t: &str, f: &Path) -> Result<(), String> {
        // What `cp -` would write: here, only that the drives were emptied.
        assert_eq!(std::fs::read_dir(&self.drive).unwrap().count(), 0);
        self.inner.copy_in(m, s, t, f).await
    }
    async fn mounts(&self, _: &str, _: &str) -> Result<Vec<Mount>, String> {
        Ok(vec![
            Mount {
                destination: "/data".into(),
                source: self.volume.clone(),
            },
            Mount {
                destination: "/data/1".into(),
                source: self.drive.clone(),
            },
        ])
    }
}

#[tokio::test]
async fn a_checked_dump_is_put_back_into_emptied_volumes_with_the_services_stopped() {
    let dir = TempDir::new();
    let (volume, drive) = (dir.path().join("volume"), dir.path().join("drive"));
    std::fs::create_dir_all(volume.join("1")).unwrap();
    std::fs::create_dir_all(volume.join("old/dir")).unwrap();
    std::fs::write(volume.join("stale"), b"x").unwrap();
    std::fs::create_dir_all(&drive).unwrap();
    std::fs::write(drive.join("part"), b"y").unwrap();
    let project = OnDisk {
        inner: FakeProject::new(),
        volume: volume.clone(),
        drive,
    };
    let root = dir.path().join("backups");
    let Outcome::Checked(_) = dump(&project, &ROOMY, &root, &asked("one")).await else {
        panic!("not dumped");
    };

    let n = restore(&project, &root, "lake-rustfs", "one")
        .await
        .unwrap();
    assert_eq!(n, 1);
    let entries: Vec<_> = std::fs::read_dir(&volume)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(entries, ["1"], "the drive's mount point is kept");
    let calls = project.inner.calls();
    assert_eq!(
        calls[4..],
        [
            "running lake-rustfs",
            "stop rustfs,gate",
            "cp in rustfs:/",
            "start rustfs,gate"
        ]
    );
}

#[tokio::test]
async fn a_damaged_or_missing_dump_changes_nothing() {
    let dir = TempDir::new();
    let project = FakeProject::new();
    let root = dir.path().join("backups");
    let missing = restore(&project, &root, "lake-rustfs", "one").await;
    assert!(missing.unwrap_err().contains("no checked dump"));
    assert!(restore(&project, &root, "lake-rustfs", "../x")
        .await
        .is_err());

    let Outcome::Checked(_) = dump(&project, &ROOMY, &root, &asked("one")).await else {
        panic!("not dumped");
    };
    let tar = root.join("lake-rustfs/one/rustfs-data.tar");
    let mut bytes = std::fs::read(&tar).unwrap();
    let last = bytes.len() - 1;
    bytes[last] = 0;
    bytes[600] ^= 1;
    std::fs::write(&tar, bytes).unwrap();
    let calls = project.calls().len();
    let why = restore(&project, &root, "lake-rustfs", "one")
        .await
        .unwrap_err();
    assert!(why.contains("rustfs-data"), "{why}");
    assert_eq!(project.calls().len(), calls, "nothing stopped");
}
