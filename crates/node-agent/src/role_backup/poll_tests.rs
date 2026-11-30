use std::sync::Mutex;
use std::time::SystemTime;

use super::*;
use crate::cert::tests::TestCa;
use crate::role_backup::tests::{asked, FakeProject, ROOMY};
use crate::testing::TempDir;

/// The core: what it asks, and every report it took.
#[derive(Default)]
struct Core {
    asked: Vec<Asked>,
    pending: Option<CallError>,
    reports: Mutex<Vec<(String, String, serde_json::Value)>>,
    refuse_report: bool,
}

#[async_trait]
impl BackupGate for Core {
    async fn pending(&self, _: &Credentials, _: &str) -> Result<Vec<Asked>, CallError> {
        match &self.pending {
            Some(e) => Err(e.clone()),
            None => Ok(self.asked.clone()),
        }
    }

    async fn report(
        &self,
        _: &Credentials,
        _: &str,
        module: &str,
        id: &str,
        outcome: &Outcome,
    ) -> Result<bool, CallError> {
        if self.refuse_report {
            return Err(CallError::Unavailable(503));
        }
        let body = report_body(outcome);
        self.reports
            .lock()
            .unwrap()
            .push((module.into(), id.into(), body));
        Ok(true)
    }
}

fn store(dir: &TempDir) -> FileStore {
    let store = FileStore::open(dir.path()).unwrap();
    let ca = TestCa::new();
    store.write_ca(&ca.cert_pem).unwrap();
    let year = Duration::from_secs(365 * 24 * 3600);
    store
        .store_next(&ca.credentials(SystemTime::now(), year))
        .unwrap();
    store.promote().unwrap();
    store
}

#[tokio::test]
async fn each_request_is_dumped_and_reported_with_sizes_and_digests_only() {
    let dir = TempDir::new();
    let (store, root) = (store(&dir), dir.path().join("backups"));
    let core = Core {
        asked: vec![asked("one")],
        ..Core::default()
    };
    let project = FakeProject::new();
    let n = round(&store, &core, &project, &ROOMY, &root).await.unwrap();
    assert_eq!(n, 1);
    let reports = core.reports.lock().unwrap().clone();
    let (module, id, body) = &reports[0];
    assert_eq!((module.as_str(), id.as_str()), ("lake-rustfs", "one"));
    assert_eq!(body["state"], "checked");
    let volume = body["volumes"][0].as_object().unwrap();
    let keys: Vec<&str> = volume.keys().map(String::as_str).collect();
    assert_eq!(keys, ["bytes", "sha256", "volume"], "no path in the report");

    // Asked again (a report lost): the same outcome, nothing dumped twice.
    round(&store, &core, &project, &ROOMY, &root).await.unwrap();
    assert_eq!(core.reports.lock().unwrap()[1].2, *body);
    assert_eq!(project.calls().len(), 4);
}

#[tokio::test]
async fn a_core_without_the_route_or_a_lost_report_is_not_an_error_of_the_dump() {
    let dir = TempDir::new();
    let (store, root) = (store(&dir), dir.path().join("backups"));
    let old = Core {
        pending: Some(CallError::Rejected(404)),
        ..Core::default()
    };
    let project = FakeProject::new();
    assert_eq!(round(&store, &old, &project, &ROOMY, &root).await, Ok(0));
    let down = Core {
        pending: Some(CallError::Unavailable(503)),
        ..Core::default()
    };
    assert!(round(&store, &down, &project, &ROOMY, &root).await.is_err());
    let deaf = Core {
        asked: vec![asked("one")],
        refuse_report: true,
        ..Core::default()
    };
    assert_eq!(round(&store, &deaf, &project, &ROOMY, &root).await, Ok(0));
    assert!(root.join("lake-rustfs/one/checked.json").is_file());
    let failed = report_body(&Outcome::Failed("not enough free space".into()));
    assert_eq!(
        failed,
        json!({ "state": "failed", "error": "not enough free space" })
    );
}
