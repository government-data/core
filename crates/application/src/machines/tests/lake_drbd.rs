//! The lake's disk under DRBD (core decision 0109) as the service keeps it:
//! node ids given on a machine's first report, the planned switch and a
//! replica's removal refused until another copy is up to date, a leaving
//! replica out once its resource is down, a replica beside a lake on DRBD
//! given the main lake's keys, and a lake machine with a copy kept from
//! being retired.

use auth_gateway::{DrbdNode, DrbdNodeState, Lake, LakeDrbdStore, LakeRootKeyStore, LakeRootKeys};
use serde_json::json;

use super::*;

#[derive(Default)]
struct Nodes(Mutex<(Vec<DrbdNode>, Option<String>)>);

#[async_trait]
impl LakeDrbdStore for Nodes {
    async fn nodes(&self) -> Result<Vec<DrbdNode>, RepositoryError> {
        Ok(self.0.lock().unwrap().0.clone())
    }
    async fn assign(&self, machine: &MachineId, node_id: u8) -> Result<bool, RepositoryError> {
        let mut kept = self.0.lock().unwrap();
        if kept
            .0
            .iter()
            .any(|n| &n.machine_id == machine || n.node_id == node_id)
        {
            return Ok(false);
        }
        kept.0.push(DrbdNode {
            machine_id: machine.clone(),
            node_id,
            state: DrbdNodeState::Active,
            evict: false,
            report: None,
            reported_at: None,
            rollback: None,
            rollback_for: None,
        });
        Ok(true)
    }
    async fn report(
        &self,
        machine: &MachineId,
        report: &serde_json::Value,
        at: SystemTime,
    ) -> Result<(), RepositoryError> {
        for n in self
            .0
            .lock()
            .unwrap()
            .0
            .iter_mut()
            .filter(|n| &n.machine_id == machine)
        {
            n.report = Some(report.clone());
            n.reported_at = Some(at);
        }
        Ok(())
    }
    async fn set_state(
        &self,
        machine: &MachineId,
        state: DrbdNodeState,
    ) -> Result<bool, RepositoryError> {
        let mut kept = self.0.lock().unwrap();
        let n = kept.0.iter_mut().find(|n| &n.machine_id == machine);
        Ok(n.map(|n| n.state = state).is_some())
    }
    async fn set_evict(&self, machine: &MachineId, evict: bool) -> Result<bool, RepositoryError> {
        let mut kept = self.0.lock().unwrap();
        let n = kept.0.iter_mut().find(|n| &n.machine_id == machine);
        Ok(n.map(|n| n.evict = evict).is_some())
    }
    async fn set_rollback(
        &self,
        machine: &MachineId,
        rollback: Option<(auth_gateway::DrbdRollback, &str)>,
    ) -> Result<bool, RepositoryError> {
        let mut kept = self.0.lock().unwrap();
        let n = kept.0.iter_mut().find(|n| &n.machine_id == machine);
        Ok(n.map(|n| {
            n.rollback = rollback.map(|(r, _)| r);
            n.rollback_for = rollback.map(|(_, of)| of.to_string());
        })
        .is_some())
    }
    async fn forget(&self, machine: &MachineId) -> Result<(), RepositoryError> {
        self.0
            .lock()
            .unwrap()
            .0
            .retain(|n| &n.machine_id != machine);
        Ok(())
    }
    async fn address(&self) -> Result<Option<String>, RepositoryError> {
        Ok(self.0.lock().unwrap().1.clone())
    }
    async fn set_address(&self, address: Option<&str>) -> Result<(), RepositoryError> {
        self.0.lock().unwrap().1 = address.map(str::to_string);
        Ok(())
    }
}

#[derive(Default)]
struct Keys;

#[async_trait]
impl LakeRootKeyStore for Keys {
    async fn keys(&self, lake: &Lake) -> Result<LakeRootKeys, RepositoryError> {
        Ok(LakeRootKeys {
            access_key: format!("access-{}", lake.key()),
            secret_key: "s".repeat(40),
        })
    }
}

fn drbd_world() -> (World, Arc<Nodes>) {
    let nodes = Arc::new(Nodes::default());
    let w = world();
    let w = World {
        service: w
            .service
            .with_lake_drbd(nodes.clone())
            .with_lake_keys(Arc::new(Keys)),
        audit: w.audit,
        clock: w.clock,
    };
    (w, nodes)
}

impl World {
    async fn lake_machine(&self, role: MachineRole, name: &str) -> Machine {
        let (s, by, from) = (&self.service, admin(), origin());
        let token = s.issue_join_token(role, &by, &from).await.unwrap().token;
        let m = s.redeem(&token, name, &from).await.unwrap();
        s.approve(&m.id, &by, &from).await.unwrap()
    }
}

fn status(role: &str, disk: &str) -> serde_json::Value {
    json!({ "role": role, "disk_bytes": 1000, "drbd": [ { "devices": [ { "disk-state": disk } ] } ] })
}

#[tokio::test]
async fn the_first_report_gives_the_node_id_and_the_spec_follows() {
    let (w, nodes) = drbd_world();
    let s = &w.service;
    let lake = w.lake_machine(MachineRole::Lake, "lake-1").await;
    let replica = w.lake_machine(MachineRole::LakeReplica, "lake-2").await;
    s.report_lake_drbd(&lake, &json!({ "role": null }))
        .await
        .unwrap();
    let all = s.list().await.unwrap();
    let spec = s.lake_drbd_spec(&lake, &all, None).await.unwrap().unwrap();
    assert_eq!(
        (spec.node_id, spec.first),
        (0, true),
        "alone, it makes the file system"
    );
    s.report_lake_drbd(&replica, &json!({ "role": null }))
        .await
        .unwrap();
    let spec = s
        .lake_drbd_spec(&replica, &all, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((spec.node_id, spec.first), (1, false));
    let spec = s.lake_drbd_spec(&lake, &all, None).await.unwrap().unwrap();
    assert!(!spec.first, "never again once another node is there");
    assert_eq!(nodes.0.lock().unwrap().0.len(), 2);
}

#[tokio::test]
async fn a_switch_and_a_removal_wait_for_another_copy_up_to_date() {
    let (w, _) = drbd_world();
    let (s, by, from) = (&w.service, admin(), origin());
    let lake = w.lake_machine(MachineRole::Lake, "lake-1").await;
    let replica = w.lake_machine(MachineRole::LakeReplica, "lake-2").await;
    s.report_lake_drbd(&lake, &status("Primary", "UpToDate"))
        .await
        .unwrap();
    s.report_lake_drbd(&replica, &status("Secondary", "Inconsistent"))
        .await
        .unwrap();
    let all = s.list().await.unwrap();
    let refused = Err(LakeDrbdError::NotAllowed("no_peer_in_sync"));
    assert_eq!(s.evict_lake_node("lake-1", &all, &by, &from).await, refused);
    assert_eq!(
        s.evict_lake_node("lake-2", &all, &by, &from).await,
        Err(LakeDrbdError::NotAllowed("not_primary"))
    );
    assert_eq!(
        s.remove_lake_node("lake-1", &all, &by, &from).await,
        Err(LakeDrbdError::NotAllowed("primary")),
        "the machine holding the lake is switched away from first"
    );
    s.report_lake_drbd(&replica, &status("Secondary", "UpToDate"))
        .await
        .unwrap();
    s.evict_lake_node("lake-1", &all, &by, &from).await.unwrap();
    let spec = s.lake_drbd_spec(&lake, &all, None).await.unwrap().unwrap();
    assert!(spec.evict);
    // It stepped down: the ask is done.
    s.report_lake_drbd(&lake, &status("Secondary", "UpToDate"))
        .await
        .unwrap();
    let spec = s.lake_drbd_spec(&lake, &all, None).await.unwrap().unwrap();
    assert!(!spec.evict);
    let audited = format!("{:?}", w.audit.0.lock().unwrap());
    assert!(audited.contains("lake:drbd:evict"));
}

#[tokio::test]
async fn a_removed_replica_leaves_then_is_out_and_may_be_retired() {
    let (w, _) = drbd_world();
    let (s, by, from) = (&w.service, admin(), origin());
    let lake = w.lake_machine(MachineRole::Lake, "lake-1").await;
    let replica = w.lake_machine(MachineRole::LakeReplica, "lake-2").await;
    s.report_lake_drbd(&lake, &status("Primary", "UpToDate"))
        .await
        .unwrap();
    s.report_lake_drbd(&replica, &status("Secondary", "UpToDate"))
        .await
        .unwrap();
    assert_eq!(
        s.retire(&replica.id, &by, &from).await.unwrap_err(),
        MachinesError::InLakeDrbd,
        "a copy of the lake is removed first"
    );
    let all = s.list().await.unwrap();
    s.remove_lake_node("lake-2", &all, &by, &from)
        .await
        .unwrap();
    let spec = s
        .lake_drbd_spec(&replica, &all, None)
        .await
        .unwrap()
        .unwrap();
    assert!(spec.leaving);
    let layout = s.lake_drbd_layout(&all, None).await.unwrap();
    assert_eq!(layout.peers.len(), 0, "no addresses here: none written");
    s.report_lake_drbd(&replica, &json!({ "role": null }))
        .await
        .unwrap();
    assert!(
        s.lake_drbd_spec(&replica, &all, None)
            .await
            .unwrap()
            .is_none(),
        "left"
    );
    s.retire(&replica.id, &by, &from).await.unwrap();
    assert!(s
        .lake_drbd_nodes()
        .await
        .unwrap()
        .iter()
        .all(|n| n.machine_id != replica.id));
}

#[tokio::test]
async fn a_replica_beside_a_lake_on_drbd_gets_the_main_lakes_keys() {
    let (w, _) = drbd_world();
    let (s, from) = (&w.service, origin());
    let lake = w.lake_machine(MachineRole::Lake, "lake-1").await;
    let replica = w.lake_machine(MachineRole::LakeReplica, "lake-2").await;
    let before = s.machine_root_keys(&replica, &from).await.unwrap().unwrap();
    assert_eq!(before.access_key, format!("access-{}", Lake::Replica.key()));
    s.report_lake_drbd(&lake, &status("Primary", "UpToDate"))
        .await
        .unwrap();
    let after = s.machine_root_keys(&replica, &from).await.unwrap().unwrap();
    assert_eq!(after.access_key, format!("access-{}", Lake::main().key()));
}

#[tokio::test]
async fn the_lakes_address_is_ipv4_with_its_prefix() {
    let (w, nodes) = drbd_world();
    let (s, by, from) = (&w.service, admin(), origin());
    assert_eq!(
        s.set_lake_address(Some("10.0.0.50"), &by, &from).await,
        Err(LakeDrbdError::NotAllowed("address"))
    );
    s.set_lake_address(Some("10.0.0.50/24"), &by, &from)
        .await
        .unwrap();
    assert_eq!(nodes.0.lock().unwrap().1.as_deref(), Some("10.0.0.50/24"));
    s.set_lake_address(Some(" "), &by, &from).await.unwrap();
    assert_eq!(nodes.0.lock().unwrap().1, None);
}

#[tokio::test]
async fn the_first_lake_machine_leaves_once_another_holds_the_lake() {
    let (w, _) = drbd_world();
    let (s, by, from) = (&w.service, admin(), origin());
    let lake = w.lake_machine(MachineRole::Lake, "lake-1").await;
    let replica = w.lake_machine(MachineRole::LakeReplica, "lake-2").await;
    s.report_lake_drbd(&lake, &status("Secondary", "UpToDate"))
        .await
        .unwrap();
    s.report_lake_drbd(&replica, &status("Primary", "UpToDate"))
        .await
        .unwrap();
    let all = s.list().await.unwrap();
    s.remove_lake_node("lake-1", &all, &by, &from)
        .await
        .unwrap();
    let spec = s.lake_drbd_spec(&lake, &all, None).await.unwrap().unwrap();
    assert!(spec.leaving);
    assert_eq!(
        s.remove_lake_node("lake-2", &all, &by, &from).await,
        Err(LakeDrbdError::NotAllowed("primary")),
        "the last copy never leaves"
    );
    s.report_lake_drbd(&lake, &json!({ "role": null }))
        .await
        .unwrap();
    s.retire(&lake.id, &by, &from).await.unwrap();
    let all = s.list().await.unwrap();
    assert_eq!(
        crate::machines::main_lake_machine(&all).map(|m| m.name.as_str()),
        Some("lake-2"),
        "the replica is the main lake's machine once the first is retired"
    );
    assert!(s.lake_runs_drbd().await.unwrap());
    let audited = format!("{:?}", w.audit.0.lock().unwrap());
    assert!(audited.contains("lake:drbd:node-removed"));
}

#[tokio::test]
async fn a_silent_machine_is_unknown_and_leaves_only_while_another_holds_the_lake() {
    let (w, _) = drbd_world();
    let (s, by, from) = (&w.service, admin(), origin());
    let lake = w.lake_machine(MachineRole::Lake, "lake-1").await;
    let replica = w.lake_machine(MachineRole::LakeReplica, "lake-2").await;
    s.report_lake_drbd(&lake, &status("Primary", "UpToDate"))
        .await
        .unwrap();
    // lake-1 is lost: its last word stays "Primary".
    w.advance(Duration::from_secs(240));
    s.report_lake_drbd(&replica, &status("Secondary", "UpToDate"))
        .await
        .unwrap();
    let all = s.list().await.unwrap();
    let view = s.lake_drbd_view(&all).await.unwrap();
    let one = view.nodes.iter().find(|n| n.machine == "lake-1").unwrap();
    let two = view.nodes.iter().find(|n| n.machine == "lake-2").unwrap();
    assert!(one.stale && !two.stale);
    assert_eq!(
        s.evict_lake_node("lake-1", &all, &by, &from).await,
        Err(LakeDrbdError::NotAllowed("not_primary")),
        "an old report is no ground for a switch"
    );
    assert_eq!(
        s.remove_lake_node("lake-1", &all, &by, &from).await,
        Err(LakeDrbdError::NotAllowed("no_peer_holds")),
        "no machine holds the lake now: lake-1 may still"
    );
    s.report_lake_drbd(&replica, &status("Primary", "UpToDate"))
        .await
        .unwrap();
    s.remove_lake_node("lake-1", &all, &by, &from)
        .await
        .unwrap();
    // It never says it left: retired as it is, out of the layout.
    s.retire(&lake.id, &by, &from).await.unwrap();
    assert!(s
        .lake_drbd_nodes()
        .await
        .unwrap()
        .iter()
        .all(|n| n.machine_id != lake.id));
    let audited = format!("{:?}", w.audit.0.lock().unwrap());
    assert!(audited.contains("lake:drbd:node-removed-silent"));
}

#[tokio::test]
async fn an_old_up_to_date_copy_is_no_peer_in_sync() {
    let (w, _) = drbd_world();
    let (s, by, from) = (&w.service, admin(), origin());
    let lake = w.lake_machine(MachineRole::Lake, "lake-1").await;
    let replica = w.lake_machine(MachineRole::LakeReplica, "lake-2").await;
    s.report_lake_drbd(&replica, &status("Secondary", "UpToDate"))
        .await
        .unwrap();
    w.advance(Duration::from_secs(600));
    s.report_lake_drbd(&lake, &status("Primary", "UpToDate"))
        .await
        .unwrap();
    let all = s.list().await.unwrap();
    assert_eq!(
        s.evict_lake_node("lake-1", &all, &by, &from).await,
        Err(LakeDrbdError::NotAllowed("no_peer_in_sync"))
    );
    // Silent itself, beside a primary up to date: it may be taken out.
    s.remove_lake_node("lake-2", &all, &by, &from)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_promotion_by_hand_is_audited_once() {
    let (w, _) = drbd_world();
    let s = &w.service;
    let _lake = w.lake_machine(MachineRole::Lake, "lake-1").await;
    let replica = w.lake_machine(MachineRole::LakeReplica, "lake-2").await;
    let mut promoted = status("Primary", "UpToDate");
    promoted["manual_promotion"] = json!({ "at": "2026-12-11T10:00:00Z", "forced": true });
    for _ in 0..3 {
        s.report_lake_drbd(&replica, &promoted).await.unwrap();
    }
    let audited = format!("{:?}", w.audit.0.lock().unwrap());
    assert_eq!(
        audited.matches("lake:drbd:manual-promotion-forced").count(),
        1
    );
}

#[path = "lake_drbd_rollback.rs"]
mod rollback;

fn syncing(pct: f64) -> serde_json::Value {
    json!({ "role": "Secondary", "drbd": [ { "devices": [ { "disk-state": "Inconsistent" } ],
        "connections": [ { "peer_devices": [ { "replication-state": "SyncTarget",
            "percent-in-sync": pct } ] } ] } ] })
}

#[tokio::test]
async fn a_copy_being_written_shows_in_the_bell_and_ends_up_to_date_only_once() {
    use crate::notifications::memory::Memory as Bell;
    use domain::notifications::NotificationState;
    let bell = Arc::new(Bell::default());
    let (w, _) = drbd_world();
    let s = w.service.clone().with_notifications(bell.clone());
    let lake = w.lake_machine(MachineRole::Lake, "lake-1").await;
    let replica = w.lake_machine(MachineRole::LakeReplica, "lake-2").await;
    s.report_lake_drbd(&lake, &status("Primary", "UpToDate"))
        .await
        .unwrap();
    s.report_lake_drbd(&replica, &syncing(41.25)).await.unwrap();
    s.lake_notices_round().await;
    let key = "core:lake:drbd-sync:lake-2";
    let n = bell.get_key(key).expect("the copy written shows");
    assert_eq!(n.state, NotificationState::Running);
    let p = n.progress.unwrap();
    assert_eq!((p.step, p.steps), (Some(41), Some(100)));
    assert!(p.stage.unwrap().es.contains("41.2"));
    assert_eq!(n.link.as_deref(), Some("/settings/lake"));
    assert!(
        bell.get_key("core:lake:drbd-sync:lake-1").is_none(),
        "the copy the lake is read from says nothing"
    );
    let writes = bell.changes();
    s.lake_notices_round().await;
    assert_eq!(bell.changes(), writes, "nothing changed, nothing written");
    s.report_lake_drbd(&replica, &status("Secondary", "UpToDate"))
        .await
        .unwrap();
    s.lake_notices_round().await;
    let n = bell.get_key(key).unwrap();
    assert_eq!(n.state, NotificationState::Done);
    assert!(n.progress.is_none());
    let writes = bell.changes();
    s.lake_notices_round().await;
    s.lake_notices_round().await;
    assert_eq!(bell.changes(), writes, "an up-to-date copy is told once");
}

#[tokio::test]
async fn a_copy_taken_out_while_written_ends_failed() {
    use crate::notifications::memory::Memory as Bell;
    use domain::notifications::NotificationState;
    let bell = Arc::new(Bell::default());
    let (w, nodes) = drbd_world();
    let s = w.service.clone().with_notifications(bell.clone());
    let lake = w.lake_machine(MachineRole::Lake, "lake-1").await;
    let replica = w.lake_machine(MachineRole::LakeReplica, "lake-2").await;
    s.report_lake_drbd(&lake, &status("Primary", "UpToDate"))
        .await
        .unwrap();
    s.report_lake_drbd(&replica, &syncing(3.0)).await.unwrap();
    s.lake_notices_round().await;
    nodes.forget(&replica.id).await.unwrap();
    s.lake_notices_round().await;
    let n = bell.get_key("core:lake:drbd-sync:lake-2").unwrap();
    assert_eq!(n.state, NotificationState::Failed);
}

#[test]
fn a_paused_sync_target_is_still_being_written() {
    use crate::machines::lake_drbd::is_sync_target;
    assert!(is_sync_target("PausedSyncT") && !is_sync_target("SyncSource"));
}
