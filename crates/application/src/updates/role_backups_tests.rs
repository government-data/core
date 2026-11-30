use super::*;
use crate::updates::module_roles::tests::role;
use crate::updates::tests::MemoryMaintenance;
use crate::updates::InstalledModule;

async fn service() -> UpdatesService {
    let service = UpdatesService::new(Arc::new(MemoryMaintenance::default()));
    let mut module: InstalledModule = serde_json::from_value(serde_json::json!({
        "name": "lake-rustfs", "version": "0.7.0"
    }))
    .unwrap();
    module.roles = vec![role("lake"), role("lake-replica")];
    service.set_modules(vec![module]).await.unwrap();
    service
}

fn data(role: &str) -> RoleVolume {
    RoleVolume {
        role: role.into(),
        service: "rustfs".into(),
        path: "/data".into(),
        volume: "rustfs-data".into(),
    }
}

fn approved(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(m, r)| ((*m).into(), (*r).into()))
        .collect()
}

fn checked() -> NodeDump {
    NodeDump::Checked(vec![DumpedVolume {
        volume: "rustfs-data".into(),
        bytes: 4096,
        sha256: "a".repeat(64),
    }])
}

const ID: &str = "20261130T120000Z";

#[tokio::test]
async fn checked_only_when_every_approved_machine_of_the_role_reports_checked() {
    let s = service().await;
    s.request_role_backup("lake-rustfs", ID, vec![data("lake")])
        .await
        .unwrap();
    let both = approved(&[("lake-1", "lake"), ("lake-2", "lake"), ("app-1", "worker")]);
    let state = |s: &UpdatesService| s.role_backup("lake-rustfs", ID, &both).unwrap().state;
    assert_eq!(state(&s), RoleBackupState::Pending);
    let pending = s.pending_role_backups("lake-1", "lake");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].volumes, vec![data("lake")]);
    assert!(s.pending_role_backups("app-1", "worker").is_empty());
    assert!(s.report_role_backup("lake-1", "lake", "lake-rustfs", ID, checked()));
    assert!(
        s.pending_role_backups("lake-1", "lake").is_empty(),
        "reported"
    );
    assert_eq!(s.pending_role_backups("lake-2", "lake").len(), 1);
    assert_eq!(state(&s), RoleBackupState::Pending);
    assert!(s.report_role_backup("lake-2", "lake", "lake-rustfs", ID, checked()));
    let done = s.role_backup("lake-rustfs", ID, &both).unwrap();
    assert_eq!(done.state, RoleBackupState::Checked);
    assert_eq!(done.machines.len(), 2);
    assert!(s.role_backup("lake-rustfs", "other", &both).is_none());
}

#[tokio::test]
async fn a_failed_machine_or_no_machine_of_the_role_fails() {
    let s = service().await;
    s.request_role_backup("lake-rustfs", ID, vec![data("lake")])
        .await
        .unwrap();
    let none = s.role_backup("lake-rustfs", ID, &approved(&[])).unwrap();
    assert_eq!(none.state, RoleBackupState::Failed);
    assert!(none.error.unwrap().contains("lake"));
    let one = approved(&[("lake-1", "lake")]);
    let failed = NodeDump::Failed("not enough free space".into());
    assert!(s.report_role_backup("lake-1", "lake", "lake-rustfs", ID, failed));
    let state = s.role_backup("lake-rustfs", ID, &one).unwrap().state;
    assert_eq!(state, RoleBackupState::Failed);
}

#[tokio::test]
async fn the_same_id_again_keeps_the_reports_and_a_new_id_replaces_it() {
    let s = service().await;
    let one = approved(&[("lake-1", "lake")]);
    s.request_role_backup("lake-rustfs", ID, vec![data("lake")])
        .await
        .unwrap();
    assert!(s.report_role_backup("lake-1", "lake", "lake-rustfs", ID, checked()));
    s.request_role_backup("lake-rustfs", ID, vec![data("lake")])
        .await
        .unwrap();
    let state = s.role_backup("lake-rustfs", ID, &one).unwrap().state;
    assert_eq!(state, RoleBackupState::Checked, "asked twice: one request");
    s.request_role_backup("lake-rustfs", "next", vec![data("lake")])
        .await
        .unwrap();
    assert!(s.role_backup("lake-rustfs", ID, &one).is_none());
    assert!(!s.report_role_backup("lake-1", "lake", "lake-rustfs", ID, checked()));
    assert_eq!(s.pending_role_backups("lake-1", "lake")[0].id, "next");
}

#[tokio::test]
async fn a_bad_request_is_refused() {
    let s = service().await;
    let mut other = data("lake");
    other.service = "admin".into();
    let mut path = data("lake");
    path.path = "/data/../etc".into();
    for (module, id, volumes) in [
        ("docs", ID, vec![data("lake")]),
        ("lake-rustfs", "../x", vec![data("lake")]),
        ("lake-rustfs", ID, vec![]),
        ("lake-rustfs", ID, vec![data("trino-worker")]),
        ("lake-rustfs", ID, vec![other]),
        ("lake-rustfs", ID, vec![path]),
    ] {
        let refused = s.request_role_backup(module, id, volumes).await;
        assert!(
            matches!(refused, Err(UpdatesError::Invalid(..))),
            "{module} {id}"
        );
    }
    assert!(s.pending_role_backups("lake-1", "lake").is_empty());
}

#[tokio::test]
async fn a_volume_of_two_roles_is_held_by_the_machines_of_either() {
    let s = service().await;
    let volumes = vec![data("lake"), data("lake-replica")];
    s.request_role_backup("lake-rustfs", ID, volumes)
        .await
        .unwrap();
    let one = approved(&[("lake-1", "lake")]);
    let pending = s.role_backup("lake-rustfs", ID, &one).unwrap();
    assert_eq!(
        pending.state,
        RoleBackupState::Pending,
        "no replica machine: lake-1 alone"
    );
    assert_eq!(pending.machines.len(), 1);
    assert!(s.report_role_backup("lake-1", "lake", "lake-rustfs", ID, checked()));
    let state = s.role_backup("lake-rustfs", ID, &one).unwrap().state;
    assert_eq!(state, RoleBackupState::Checked);
    let both = approved(&[("lake-1", "lake"), ("replica-1", "lake-replica")]);
    let state = s.role_backup("lake-rustfs", ID, &both).unwrap().state;
    assert_eq!(
        state,
        RoleBackupState::Pending,
        "the replica machine dumps too"
    );
}
