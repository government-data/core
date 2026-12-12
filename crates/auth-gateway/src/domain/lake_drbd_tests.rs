use std::time::SystemTime;

use serde_json::json;

use super::*;

fn machine(id: &str, role: MachineRole, state: MachineState, address: Option<&str>) -> Machine {
    Machine {
        id: MachineId::new(id),
        name: id.into(),
        role,
        pool: None,
        state,
        version: None,
        cert_serial: None,
        cert_not_after: None,
        cert_serial_next: None,
        cert_not_after_next: None,
        created_at: SystemTime::UNIX_EPOCH,
        approved_at: None,
        approved_by: None,
        retired_at: None,
        retired_by: None,
        address: address.map(str::to_string),
        drives: Some(1),
    }
}

fn node(id: &str, node_id: u8, state: DrbdNodeState, disk: Option<u64>) -> DrbdNode {
    DrbdNode {
        machine_id: MachineId::new(id),
        node_id,
        state,
        evict: false,
        report: disk.map(|d| json!({ "role": "Secondary", "disk_bytes": d })),
        reported_at: None,
    }
}

#[test]
fn the_first_lake_machine_is_node_zero_and_a_replica_the_lowest_free() {
    let lake = machine("lake-1", MachineRole::Lake, MachineState::Approved, None);
    let replica = machine(
        "lake-2",
        MachineRole::LakeReplica,
        MachineState::Approved,
        None,
    );
    assert_eq!(next_node_id(&lake, &[]), Some(0));
    assert_eq!(next_node_id(&replica, &[0]), Some(1));
    assert_eq!(next_node_id(&replica, &[0, 1, 3]), Some(2));
    assert_eq!(next_node_id(&lake, &[0]), Some(1));
    let all: Vec<u8> = (0..=MAX_LAKE_NODE_ID).collect();
    assert_eq!(next_node_id(&replica, &all), None);
}

#[test]
fn a_lake_alone_has_no_tiebreaker_and_two_disks_take_the_master() {
    use DrbdNodeState::{Active, Left};
    let all = vec![
        machine(
            "lake-1",
            MachineRole::Lake,
            MachineState::Approved,
            Some("10.0.0.11"),
        ),
        machine(
            "lake-2",
            MachineRole::LakeReplica,
            MachineState::Approved,
            Some("10.0.0.12"),
        ),
    ];
    let master = Some(("qd-master", "10.0.0.10"));
    let alone = drbd_layout(&all, &[node("lake-1", 0, Active, None)], master);
    assert_eq!(alone.disks(), 1);
    assert!(!alone.tiebreaker());
    let two = [
        node("lake-1", 0, Active, None),
        node("lake-2", 1, Active, None),
    ];
    let both = drbd_layout(&all, &two, master);
    assert_eq!(both.disks(), 2);
    assert!(both.tiebreaker());
    let tb = both.peers.last().unwrap();
    assert_eq!(
        (tb.node_id, tb.name.as_str(), tb.address.as_str()),
        (31, "qd-master", "10.0.0.10")
    );
    let left = [
        node("lake-1", 0, Active, None),
        node("lake-2", 1, Left, None),
    ];
    assert_eq!(
        drbd_layout(&all, &left, master).peers.len(),
        1,
        "a node that left is out"
    );
    assert_eq!(
        drbd_layout(&all, &two, None).peers.len(),
        2,
        "no master address, no tiebreaker"
    );
}

#[test]
fn a_retired_or_addressless_machine_is_out_of_the_layout() {
    use DrbdNodeState::Active;
    let all = vec![
        machine(
            "lake-1",
            MachineRole::Lake,
            MachineState::Approved,
            Some("10.0.0.11"),
        ),
        machine(
            "lake-2",
            MachineRole::LakeReplica,
            MachineState::Retired,
            Some("10.0.0.12"),
        ),
        machine(
            "lake-3",
            MachineRole::LakeReplica,
            MachineState::Approved,
            None,
        ),
    ];
    let nodes = [
        node("lake-1", 0, Active, None),
        node("lake-2", 1, Active, None),
        node("lake-3", 2, Active, None),
    ];
    let layout = drbd_layout(&all, &nodes, Some(("m", "10.0.0.10")));
    assert_eq!(layout.peers.len(), 1);
}

#[test]
fn the_spec_says_first_only_for_a_lone_first_node_and_grows_to_the_smallest_disk() {
    use DrbdNodeState::{Active, Leaving};
    let one = [node("lake-1", 0, Active, Some(10))];
    let layout = DrbdLayout::default();
    let spec = drbd_spec(
        &MachineId::new("lake-1"),
        &one,
        &layout,
        Some("10.0.0.50/24"),
    )
    .unwrap();
    assert!(spec.first);
    assert_eq!(spec.grow_to, Some(10));
    assert_eq!(spec.address.as_deref(), Some("10.0.0.50/24"));
    let two = [
        node("lake-1", 0, Active, Some(12)),
        node("lake-2", 1, Active, Some(11)),
    ];
    let spec = drbd_spec(&MachineId::new("lake-1"), &two, &layout, None).unwrap();
    assert!(!spec.first);
    assert_eq!(spec.grow_to, Some(11));
    let unknown = [
        node("lake-1", 0, Active, Some(12)),
        node("lake-2", 1, Active, None),
    ];
    let spec = drbd_spec(&MachineId::new("lake-1"), &unknown, &layout, None).unwrap();
    assert_eq!(
        spec.grow_to, None,
        "a node that did not say its disk holds the growth"
    );
    let leaving = [
        node("lake-1", 0, Active, Some(12)),
        node("lake-2", 1, Leaving, Some(9)),
    ];
    let spec = drbd_spec(&MachineId::new("lake-2"), &leaving, &layout, None).unwrap();
    assert!(spec.leaving);
    assert_eq!(
        spec.grow_to,
        Some(12),
        "a leaving node does not hold the growth"
    );
    assert!(drbd_spec(&MachineId::new("other"), &leaving, &layout, None).is_none());
}

#[test]
fn a_report_older_than_three_minutes_is_not_believed() {
    let at = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000);
    let mut n = node("lake-1", 0, DrbdNodeState::Active, Some(10));
    n.report = Some(json!({ "role": "Primary" }));
    n.reported_at = Some(at);
    assert!(n.fresh_report(at + DRBD_REPORT_FRESH).is_some());
    assert!(!n.stale(at + DRBD_REPORT_FRESH));
    let later = at + DRBD_REPORT_FRESH + std::time::Duration::from_secs(1);
    assert!(n.fresh_report(later).is_none());
    assert!(n.stale(later));
    let never = node("lake-2", 1, DrbdNodeState::Active, None);
    assert!(never.fresh_report(at).is_none() && !never.stale(at));
}
