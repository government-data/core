//! A lake's root keys, handed to an approved machine of a lake role (R3 of
//! 2026-11-29): made once per lake, audited every time without them.

use auth_gateway::{Lake, LakeRootKeyStore, LakeRootKeys};

use super::install_files::installing;
use super::*;

/// One pair per lake, made the first time; how many times they were made.
#[derive(Default)]
struct Keys(Mutex<Vec<(String, LakeRootKeys)>>);

#[async_trait]
impl LakeRootKeyStore for Keys {
    async fn keys(&self, lake: &Lake) -> Result<LakeRootKeys, RepositoryError> {
        let mut kept = self.0.lock().unwrap();
        if let Some((_, keys)) = kept.iter().find(|(l, _)| *l == lake.key()) {
            return Ok(keys.clone());
        }
        let n = kept.len();
        let keys = LakeRootKeys {
            access_key: format!("qdaccess{n}"),
            secret_key: format!("secret{n}{}", "s".repeat(30)),
        };
        kept.push((lake.key(), keys.clone()));
        Ok(keys)
    }
}

fn with_keys(keys: Arc<Keys>) -> World {
    let w = installing("https://qd.example", true);
    World {
        service: w.service.with_lake_keys(keys),
        audit: w.audit,
        clock: w.clock,
    }
}

#[tokio::test]
async fn an_approved_replica_gets_its_lakes_keys_the_same_each_time_audited() {
    let keys = Arc::new(Keys::default());
    let w = with_keys(keys.clone());
    let s = &w.service;
    let (by, from) = (admin(), origin());
    let issued = s.issue_join_token(MachineRole::LakeReplica, None, &by, &from);
    let issued = issued.await.unwrap();
    let machine = s.join(&issued.token, "replica-1", "csr", &from).await;
    let machine = machine.unwrap().machine;
    for _ in 0..2 {
        let given = s.machine_root_keys(&machine, &from).await.unwrap().unwrap();
        assert_eq!(given.access_key, "qdaccess0");
    }
    assert_eq!(keys.0.lock().unwrap().len(), 1, "made once");
    let events = w.audit.0.lock().unwrap().clone();
    let given: Vec<_> = events
        .iter()
        .filter(|e| e.event_type == AuditEventType::CredentialsIssued)
        .collect();
    assert_eq!(given.len(), 2);
    assert_eq!(given[0].resource, "lake/replica");
    let logged = format!("{events:?}");
    assert!(!logged.contains("secret0") && !logged.contains("qdaccess0"));
}

#[tokio::test]
async fn no_keys_for_another_role_or_without_the_store() {
    let keys = Arc::new(Keys::default());
    let w = with_keys(keys.clone());
    let s = &w.service;
    let from = origin();
    let worker = w.issue().await;
    let worker = s.join(&worker.token, "worker-1", "csr", &from).await;
    let worker = worker.unwrap().machine;
    assert_eq!(s.machine_root_keys(&worker, &from).await, Ok(None));
    assert!(keys.0.lock().unwrap().is_empty(), "nothing made");
    let bare = world();
    assert_eq!(
        bare.service.machine_root_keys(&worker, &from).await,
        Ok(None)
    );
}
