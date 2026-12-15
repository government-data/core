use std::time::{Duration, SystemTime};

use super::*;
use crate::domain::machine::MachineId;

fn names(n: &[&str]) -> Vec<String> {
    n.iter().map(|s| s.to_string()).collect()
}

fn lake(name: &str, pool: Option<&str>, state: MachineState, drives: Option<u16>) -> Machine {
    Machine {
        id: MachineId::new(format!("id-{name}")),
        name: name.into(),
        role: MachineRole::Lake,
        pool: pool.map(str::to_string),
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
        address: None,
        drives,
    }
}

fn approved(name: &str, pool: Option<&str>, drives: u16) -> Machine {
    lake(name, pool, MachineState::Approved, Some(drives))
}

fn plan(name: &str, nodes: &[&str]) -> PoolPlan {
    PoolPlan {
        name: name.into(),
        nodes: names(nodes),
        formed: None,
        decommissioning: None,
        removed: None,
    }
}

fn formed(mut p: PoolPlan, drives: u16) -> PoolPlan {
    p.formed = Some(FormedPool {
        at: SystemTime::UNIX_EPOCH + Duration::from_secs(1),
        drives,
    });
    p
}

fn four(prefix: &str) -> Vec<String> {
    (1..=4).map(|i| format!("{prefix}{i}")).collect()
}

fn plan4(name: &str, prefix: &str) -> PoolPlan {
    let nodes = four(prefix);
    let refs: Vec<&str> = nodes.iter().map(String::as_str).collect();
    plan(name, &refs)
}

fn nodes_of(pool: &str, prefix: &str, drives: u16) -> Vec<Machine> {
    four(prefix)
        .iter()
        .map(|n| approved(n, Some(pool), drives))
        .collect()
}

#[test]
fn a_plan_names_four_distinct_consecutive_nodes() {
    let p = names(&[" lake-p1 ", "lake-p2", "lake-p3", "lake-p4"]);
    assert_eq!(check_plan("p1", &p).unwrap(), four("lake-p"));
    let nine = names(&["lake-9", "lake-10", "lake-11", "lake-12"]);
    assert_eq!(check_plan("more", &nine).unwrap(), nine);
    let refused = |name: &str, nodes: &[&str]| check_plan(name, &names(nodes)).unwrap_err();
    assert_eq!(
        refused("main", &["a1", "a2", "a3", "a4"]),
        PlanRefusal::Name
    );
    assert_eq!(
        refused("Pool", &["a1", "a2", "a3", "a4"]),
        PlanRefusal::Name
    );
    for wrong in [
        &["", " "][..],
        &["a1"],
        &["a1", "a2", "a3"],
        &["a1", "a2", "a3", "a4", "a5"],
        &["a1", "a1", "a2", "a3"],
    ] {
        assert_eq!(refused("more", wrong), PlanRefusal::Nodes, "{wrong:?}");
    }
    assert_eq!(
        refused("more", &["lake_1", "lake_2", "lake_3", "lake_4"]),
        PlanRefusal::NodeName
    );
    for bad in [
        &["lake-2", "lake-4", "lake-5", "lake-6"][..],
        &["lake-3", "lake-2", "lake-4", "lake-5"],
        &["lake-01", "lake-02", "lake-03", "lake-04"],
        &["lake", "lake-1", "lake-2", "lake-3"],
    ] {
        assert_eq!(refused("more", bad), PlanRefusal::NotConsecutive, "{bad:?}");
    }
}

#[test]
fn before_a_move_no_pool_forms() {
    let all = nodes_of("p1", "lake-p", 1);
    let out = layout(&MoveStage::None, &[plan4("p1", "lake-p")], &all);
    assert!(out.pools.is_empty() && out.spec().is_empty());
    assert_eq!(out.waiting, [("p1".to_string(), Waiting::NotMoved)]);
}

#[test]
fn the_moves_pool_forms_alone_once_its_four_nodes_have_one_drive() {
    let stage = MoveStage::Target("p1".into());
    let plans = [plan4("p1", "lake-p"), plan4("p2", "lake-q")];
    let mut all = nodes_of("p1", "lake-p", 1);
    all.extend(nodes_of("p2", "lake-q", 1));
    // Three of four approved: it waits for the fourth.
    let out = layout(&stage, &plans, &all[1..]);
    assert_eq!(
        out.waiting[0],
        ("p1".to_string(), Waiting::Nodes(names(&["lake-p1"])))
    );
    let out = layout(&stage, &plans, &all);
    assert_eq!(out.spec(), "lake-p1,lake-p2,lake-p3,lake-p4:1");
    assert_eq!(out.newly_formed, [("p1".to_string(), 1)]);
    // Another pool waits for the move to finish.
    assert_eq!(out.waiting, [("p2".to_string(), Waiting::NotMoved)]);
    assert!(out.has_node("lake-p3") && !out.has_node("lake-q1"));
    // A node with two drives keeps it waiting.
    let mut two = nodes_of("p1", "lake-p", 1);
    two[2].drives = Some(2);
    let out = layout(&stage, &plans[..1], &two);
    assert_eq!(out.waiting, [("p1".to_string(), Waiting::Drives)]);
    // A node of another pool, or of another role, is not one of its nodes.
    let mut other = nodes_of("p1", "lake-p", 1);
    other[0].pool = Some("p2".into());
    let out = layout(&stage, &plans[..1], &other);
    assert_eq!(
        out.waiting,
        [("p1".to_string(), Waiting::Nodes(names(&["lake-p1"])))]
    );
}

#[test]
fn once_moved_the_moves_pool_is_first_and_others_follow_in_order() {
    let stage = MoveStage::Moved("p1".into());
    // Planned in another order: the move's pool still comes first.
    let plans = [
        plan4("p2", "lake-q"),
        formed(plan4("p1", "lake-p"), 1),
        plan4("p3", "lake-r"),
    ];
    let mut all = nodes_of("p1", "lake-p", 1);
    all.extend(nodes_of("p3", "lake-r", 1));
    let out = layout(&stage, &plans, &all);
    assert_eq!(out.spec(), "lake-p1,lake-p2,lake-p3,lake-p4:1");
    assert_eq!(out.waiting[1], ("p3".to_string(), Waiting::Earlier));
    all.extend(nodes_of("p2", "lake-q", 1));
    let out = layout(&stage, &plans, &all);
    assert_eq!(
        out.spec(),
        "lake-p1,lake-p2,lake-p3,lake-p4:1 lake-q1,lake-q2,lake-q3,lake-q4:1 \
         lake-r1,lake-r2,lake-r3,lake-r4:1"
    );
    assert_eq!(
        out.newly_formed,
        [("p2".to_string(), 1), ("p3".to_string(), 1)]
    );
    // A formed pool stays with its nodes retired.
    let retired: Vec<Machine> = all
        .iter()
        .map(|m| Machine {
            state: MachineState::Retired,
            ..m.clone()
        })
        .collect();
    let plans: Vec<PoolPlan> = plans.into_iter().map(|p| formed(p, 1)).collect();
    let out = layout(&stage, &plans, &retired);
    assert_eq!(out.pools.len(), 3);
}

#[test]
fn a_removed_pool_leaves_the_layout_and_its_nodes_are_named() {
    let stage = MoveStage::Moved("p1".into());
    let first = formed(plan4("p1", "lake-p"), 1);
    let mut second = formed(plan4("p2", "lake-q"), 1);
    second.decommissioning = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(2));
    assert!(second.in_lake());
    let mut all = nodes_of("p1", "lake-p", 1);
    all.extend(nodes_of("p2", "lake-q", 1));
    // While its decommission runs it stays in the list.
    let out = layout(&stage, &[first.clone(), second.clone()], &all);
    assert_eq!(out.pools.len(), 2);

    second.removed = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(3));
    assert!(!second.in_lake());
    let out = layout(&stage, &[first, second], &all);
    assert_eq!(out.spec(), "lake-p1,lake-p2,lake-p3,lake-p4:1");
    assert!(out.was_removed("p2") && !out.was_removed("p1"));
    assert!(!out.has_node("lake-q1"));
}
