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

#[test]
fn a_plan_names_one_node_or_consecutive_ones() {
    assert_eq!(
        check_plan("more", &names(&[" lake-2 "])).unwrap(),
        ["lake-2"]
    );
    let three = names(&["lake-8", "lake-9", "lake-10"]);
    assert_eq!(check_plan("more", &three).unwrap(), three);
    let refused = |name: &str, nodes: &[&str]| check_plan(name, &names(nodes)).unwrap_err();
    assert_eq!(refused("main", &["lake-2"]), PlanRefusal::Name);
    assert_eq!(refused("Pool", &["lake-2"]), PlanRefusal::Name);
    assert_eq!(refused("more", &["", " "]), PlanRefusal::Nodes);
    let seventeen: Vec<String> = (1..=17).map(|i| format!("n{i}")).collect();
    assert_eq!(
        check_plan("more", &seventeen).unwrap_err(),
        PlanRefusal::Nodes
    );
    assert_eq!(refused("more", &["lake_2"]), PlanRefusal::NodeName);
    assert_eq!(refused("more", &["-lake"]), PlanRefusal::NodeName);
    for bad in [
        &["lake-2", "lake-4"][..],
        &["lake-3", "lake-2"],
        &["lake-2", "store-3"],
        &["lake", "lake-1"],
        &["lake-01", "lake-02"],
        &["7", "8"],
    ] {
        assert_eq!(refused("more", bad), PlanRefusal::NotConsecutive, "{bad:?}");
    }
}

#[test]
fn a_lake_of_one_pool_has_no_layout() {
    let main = approved("lake-1", None, 4);
    let out = layout(Some(&main), &[], std::slice::from_ref(&main));
    assert_eq!(out, LakeLayout::default());
    assert_eq!(out.spec(), "");
}

#[test]
fn a_pool_forms_once_every_node_is_approved_with_the_same_drives() {
    let main = approved("lake-1", None, 4);
    let plans = [plan("more", &["lake-2", "lake-3"])];
    let pending = lake("lake-3", Some("more"), MachineState::Pending, Some(2));
    let all = [main.clone(), approved("lake-2", Some("more"), 2), pending];
    let out = layout(Some(&main), &plans, &all);
    assert!(out.pools.is_empty());
    assert_eq!(
        out.waiting,
        [("more".to_string(), Waiting::Nodes(names(&["lake-3"])))]
    );
    assert!(out.waits("more"));

    let all = [
        main.clone(),
        approved("lake-2", Some("more"), 2),
        approved("lake-3", Some("more"), 2),
    ];
    let out = layout(Some(&main), &plans, &all);
    assert_eq!(out.spec(), "lake-1:4 lake-2,lake-3:2");
    assert_eq!(out.newly_formed, [("more".to_string(), 2)]);
    assert!(out.has_node("lake-1") && out.has_node("lake-3") && !out.has_node("lake-4"));

    let all = [
        main.clone(),
        approved("lake-2", Some("more"), 2),
        approved("lake-3", Some("more"), 4),
    ];
    let out = layout(Some(&main), &plans, &all);
    assert_eq!(out.waiting, [("more".to_string(), Waiting::Drives)]);
}

#[test]
fn a_node_must_be_of_its_pool_and_say_its_drives() {
    let main = approved("lake-1", None, 4);
    let plans = [plan("more", &["lake-2"])];
    for node in [
        approved("lake-2", None, 4),
        approved("lake-2", Some("other"), 4),
        lake("lake-2", Some("more"), MachineState::Approved, None),
    ] {
        let out = layout(Some(&main), &plans, &[main.clone(), node]);
        assert!(out.pools.is_empty());
    }
    let one_drive = approved("lake-2", Some("more"), 1);
    let out = layout(Some(&main), &plans, &[main.clone(), one_drive]);
    assert_eq!(out.waiting, [("more".to_string(), Waiting::Drives)]);
}

#[test]
fn a_main_lake_of_one_drive_or_unknown_drives_takes_no_pool() {
    let plans = [plan("more", &["lake-2"])];
    for main in [
        approved("lake-1", None, 1),
        lake("lake-1", None, MachineState::Approved, None),
    ] {
        let all = [main.clone(), approved("lake-2", Some("more"), 4)];
        let out = layout(Some(&main), &plans, &all);
        assert!(out.pools.is_empty());
        assert_eq!(out.waiting, [("more".to_string(), Waiting::MainCannotGrow)]);
    }
    let out = layout(None, &plans, &[approved("lake-2", Some("more"), 4)]);
    assert_eq!(out.waiting, [("more".to_string(), Waiting::MainCannotGrow)]);
}

#[test]
fn pools_form_in_order_and_a_formed_one_stays() {
    let main = approved("lake-1", None, 4);
    let plans = [plan("second", &["lake-2"]), plan("third", &["lake-3"])];
    // The third's node is there, the second's not: neither forms.
    let all = [main.clone(), approved("lake-3", Some("third"), 4)];
    let out = layout(Some(&main), &plans, &all);
    assert!(out.pools.is_empty());
    assert_eq!(out.waiting[1], ("third".to_string(), Waiting::Earlier));

    // Formed, the second stays even with its node retired; the third forms.
    let plans = [
        formed(plan("second", &["lake-2"]), 4),
        plan("third", &["lake-3"]),
    ];
    let retired = lake("lake-2", Some("second"), MachineState::Retired, Some(4));
    let all = [main.clone(), retired, approved("lake-3", Some("third"), 2)];
    let out = layout(Some(&main), &plans, &all);
    assert_eq!(out.spec(), "lake-1:4 lake-2:4 lake-3:2");
    assert_eq!(out.newly_formed, [("third".to_string(), 2)]);
}

#[test]
fn a_removed_pool_leaves_the_layout_and_its_nodes_are_named() {
    let main = approved("lake-1", None, 4);
    let mut second = formed(plan("second", &["lake-2"]), 4);
    second.decommissioning = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(2));
    assert!(second.in_lake());
    let third = formed(plan("third", &["lake-3"]), 4);
    let all = [
        main.clone(),
        approved("lake-2", Some("second"), 4),
        approved("lake-3", Some("third"), 4),
    ];
    // While its decommission runs it stays in the list.
    let out = layout(Some(&main), &[second.clone(), third.clone()], &all);
    assert_eq!(out.spec(), "lake-1:4 lake-2:4 lake-3:4");

    second.removed = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(3));
    assert!(!second.in_lake());
    let out = layout(Some(&main), &[second.clone(), third], &all);
    assert_eq!(out.spec(), "lake-1:4 lake-3:4");
    assert!(out.was_removed("second") && !out.was_removed("third"));
    assert!(!out.has_node("lake-2"));

    // The last pool beside the main one out: a lake of one pool again.
    let out = layout(Some(&main), &[second], &all[..2]);
    assert!(out.pools.is_empty());
    assert_eq!(out.removed, ["second".to_string()]);
}
