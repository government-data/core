//! The lake's rollback point for an update (2026-12-13): a copy up to date
//! kept apart instead of a dump, released after, or taking the lake back
//! when the update is restored, each step moved on by the nodes' reports.

use auth_gateway::DrbdRollback;
use serde_json::json;

use super::*;
use crate::machines::{RollbackAction, RollbackPath};

fn rep(role: &str, disk: &str, connections: &[(&str, &str)], mounted: bool) -> serde_json::Value {
    let connections: Vec<_> = connections
        .iter()
        .map(|(n, s)| json!({ "name": n, "connection-state": s }))
        .collect();
    json!({ "role": role, "mounted": mounted, "disk_bytes": 1000,
            "drbd": [ { "devices": [ { "disk-state": disk } ], "connections": connections } ] })
}

fn replica(machine: &str, state: &'static str) -> RollbackPath {
    RollbackPath::Replica {
        machine: machine.into(),
        state,
    }
}

fn part(nodes: &Nodes, i: usize) -> Option<DrbdRollback> {
    nodes.0.lock().unwrap().0[i].rollback
}

async fn two_copies(w: &World) -> (Machine, Machine) {
    let s = &w.service;
    let one = w.lake_machine(MachineRole::Lake, "lake-1").await;
    let two = w.lake_machine(MachineRole::LakeReplica, "lake-2").await;
    let holding = rep("Primary", "UpToDate", &[("lake-2", "Connected")], true);
    s.report_lake_drbd(&one, &holding).await.unwrap();
    let copy = rep("Secondary", "UpToDate", &[("lake-1", "Connected")], false);
    s.report_lake_drbd(&two, &copy).await.unwrap();
    (one, two)
}

#[tokio::test]
async fn an_up_to_date_copy_is_kept_apart_then_released() {
    let (w, nodes) = drbd_world();
    let s = &w.service;
    let (one, two) = two_copies(&w).await;
    assert_eq!(
        s.lake_rollback_point_now().await.unwrap(),
        replica("lake-2", "candidate")
    );
    assert_eq!(
        s.replica_sync(&[crate::machines::REPLICATED.to_string()])
            .await,
        crate::machines::ReplicaSync::InSync,
        "the update does not dump the lake"
    );
    let asked = s
        .lake_rollback("u1", RollbackAction::SetAside)
        .await
        .unwrap();
    assert_eq!(asked, replica("lake-2", "asked"));
    let again = s
        .lake_rollback("u1", RollbackAction::SetAside)
        .await
        .unwrap();
    assert_eq!(again, asked, "the same request again");
    let all = s.list().await.unwrap();
    let spec = s.lake_drbd_spec(&two, &all, None).await.unwrap().unwrap();
    assert_eq!(spec.rollback, Some(DrbdRollback::Aside));
    let apart = rep("Secondary", "Outdated", &[("lake-1", "StandAlone")], false);
    s.report_lake_drbd(&two, &apart).await.unwrap();
    assert_eq!(part(&nodes, 1), Some(DrbdRollback::Apart));
    let read = s.lake_rollback("u1", RollbackAction::Read).await.unwrap();
    assert_eq!(read, replica("lake-2", "apart"));
    let by = (admin(), origin());
    assert_eq!(
        s.evict_lake_node("lake-1", &all, &by.0, &by.1).await,
        Err(LakeDrbdError::NotAllowed("no_peer_in_sync")),
        "a copy kept apart is no copy to switch to"
    );
    let released = s
        .lake_rollback("u1", RollbackAction::Release)
        .await
        .unwrap();
    assert_eq!(released, replica("", "released"));
    assert_eq!(part(&nodes, 1), None);
    let spec = s.lake_drbd_spec(&one, &all, None).await.unwrap().unwrap();
    assert_eq!(spec.rollback, None);
    let audited = format!("{:?}", w.audit.0.lock().unwrap());
    assert!(audited.contains("lake:drbd:rollback-aside"));
    assert!(audited.contains("lake:drbd:rollback-released"));
}

#[tokio::test]
async fn without_an_up_to_date_copy_the_lake_is_dumped() {
    let (w, _) = drbd_world();
    let s = &w.service;
    assert_eq!(
        s.lake_rollback("u1", RollbackAction::SetAside)
            .await
            .unwrap(),
        RollbackPath::None,
        "no lake on DRBD: as before"
    );
    let one = w.lake_machine(MachineRole::Lake, "lake-1").await;
    let two = w.lake_machine(MachineRole::LakeReplica, "lake-2").await;
    let holding = rep("Primary", "UpToDate", &[("lake-2", "Connected")], true);
    s.report_lake_drbd(&one, &holding).await.unwrap();
    let syncing = rep(
        "Secondary",
        "Inconsistent",
        &[("lake-1", "Connected")],
        false,
    );
    s.report_lake_drbd(&two, &syncing).await.unwrap();
    assert!(matches!(
        s.lake_rollback("u1", RollbackAction::SetAside)
            .await
            .unwrap(),
        RollbackPath::Dump(_)
    ));
    assert_eq!(
        s.replica_sync(&[crate::machines::REPLICATED.to_string()])
            .await,
        crate::machines::ReplicaSync::NoReplica
    );
}

#[tokio::test]
async fn a_restored_update_puts_the_lake_back_on_the_copy() {
    let (w, nodes) = drbd_world();
    let s = &w.service;
    let (one, two) = two_copies(&w).await;
    s.lake_rollback("u1", RollbackAction::SetAside)
        .await
        .unwrap();
    let apart = rep("Secondary", "Outdated", &[("lake-1", "StandAlone")], false);
    s.report_lake_drbd(&two, &apart).await.unwrap();
    let reverting = s.lake_rollback("u1", RollbackAction::Revert).await.unwrap();
    assert_eq!(reverting, replica("lake-2", "reverting"));
    assert_eq!(part(&nodes, 0), Some(DrbdRollback::StepDown));
    let all = s.list().await.unwrap();
    let spec = s.lake_drbd_spec(&one, &all, None).await.unwrap().unwrap();
    assert_eq!(spec.rollback_peer, Some(1));
    // Still connected to its copy: not handed yet.
    let down = rep("Secondary", "UpToDate", &[("lake-2", "Connected")], false);
    s.report_lake_drbd(&one, &down).await.unwrap();
    assert_eq!(part(&nodes, 1), Some(DrbdRollback::Apart));
    let down = rep("Secondary", "UpToDate", &[("lake-2", "StandAlone")], false);
    s.report_lake_drbd(&one, &down).await.unwrap();
    assert_eq!(part(&nodes, 1), Some(DrbdRollback::Take));
    let taken = rep("Primary", "UpToDate", &[("lake-1", "Connecting")], true);
    s.report_lake_drbd(&two, &taken).await.unwrap();
    assert_eq!(part(&nodes, 0), Some(DrbdRollback::Rejoin));
    let read = s.lake_rollback("u1", RollbackAction::Read).await.unwrap();
    assert_eq!(read, replica("lake-2", "reverted"));
    let released = s
        .lake_rollback("u1", RollbackAction::Release)
        .await
        .unwrap();
    assert_eq!(released, read, "a revert is not released half way");
    let back = rep(
        "Secondary",
        "Inconsistent",
        &[("lake-2", "Connected")],
        false,
    );
    s.report_lake_drbd(&one, &back).await.unwrap();
    assert_eq!((part(&nodes, 0), part(&nodes, 1)), (None, None));
    let audited = format!("{:?}", w.audit.0.lock().unwrap());
    assert!(audited.contains("lake:drbd:rollback-revert"));
}

#[tokio::test]
async fn a_copy_that_reconnected_is_no_rollback_point() {
    let (w, _) = drbd_world();
    let s = &w.service;
    let (_, two) = two_copies(&w).await;
    s.lake_rollback("u1", RollbackAction::SetAside)
        .await
        .unwrap();
    let apart = rep("Secondary", "Outdated", &[("lake-1", "StandAlone")], false);
    s.report_lake_drbd(&two, &apart).await.unwrap();
    let syncing = rep(
        "Secondary",
        "Inconsistent",
        &[("lake-1", "Connected")],
        false,
    );
    s.report_lake_drbd(&two, &syncing).await.unwrap();
    let read = s.lake_rollback("u1", RollbackAction::Revert).await.unwrap();
    assert_eq!(read, replica("lake-2", "lost"));
}

#[tokio::test]
async fn a_holder_not_heard_from_lately_is_not_taken_over() {
    // The core started on its restored database: the reports it holds are
    // the backup's. The copy kept apart takes the lake only once the
    // machine that held it said it stepped down (or that it does not hold it).
    let (w, nodes) = drbd_world();
    let s = &w.service;
    let (one, two) = two_copies(&w).await;
    s.lake_rollback("u1", RollbackAction::SetAside)
        .await
        .unwrap();
    let apart = rep("Secondary", "Outdated", &[("lake-1", "StandAlone")], false);
    s.report_lake_drbd(&two, &apart).await.unwrap();
    w.advance(std::time::Duration::from_secs(181));
    s.report_lake_drbd(&two, &apart).await.unwrap();
    let read = s.lake_rollback("u1", RollbackAction::Revert).await.unwrap();
    assert_eq!(read, replica("lake-2", "apart"), "not begun");
    assert_eq!(
        (part(&nodes, 0), part(&nodes, 1)),
        (None, Some(DrbdRollback::Apart))
    );
    let holding = rep("Primary", "UpToDate", &[("lake-2", "StandAlone")], true);
    s.report_lake_drbd(&one, &holding).await.unwrap();
    let reverting = s.lake_rollback("u1", RollbackAction::Revert).await.unwrap();
    assert_eq!(reverting, replica("lake-2", "reverting"));
    assert_eq!(
        part(&nodes, 0),
        Some(DrbdRollback::StepDown),
        "it steps down first"
    );
}
