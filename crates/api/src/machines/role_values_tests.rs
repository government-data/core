use std::time::SystemTime;

use auth_gateway::{Machine, MachineId, MachineRole, MachineState};

use super::{
    hosts, issuer_host, lake_values, master_hosts, values, HostOut, LakeReach, RoleSettings,
};

fn machine(name: &str, role: MachineRole, state: MachineState, address: Option<&str>) -> Machine {
    Machine {
        id: MachineId::new(format!("id-{name}")),
        name: name.into(),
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
        drives: None,
    }
}

fn settings() -> RoleSettings {
    RoleSettings {
        core_name: Some("qd-master".into()),
        warehouse: "qd-lake".into(),
        oidc_issuer: None,
    }
}

#[test]
fn a_role_gets_the_core_s_names_and_the_lake_once_one_is_approved() {
    use MachineRole::{Lake, TrinoWorker};
    use MachineState::{Approved, Pending};
    let worker = machine("worker-1", TrinoWorker, Approved, Some("10.0.0.12"));
    let pending = machine("lake-0", Lake, Pending, None);
    let before = values(
        &settings(),
        &worker,
        &[worker.clone(), pending.clone()],
        &LakeReach::default(),
    );
    assert_eq!(before["QD_MACHINE_NAME"], "worker-1");
    assert_eq!(before["QD_CORE_NAME"], "qd-master");
    assert_eq!(
        before["QD_LAKE_CHECK_URL"],
        "https://lakegate.qd-master/api/internal/machines/lake/check"
    );
    assert!(!before.contains_key("QD_LAKE_NAME"), "no lake approved yet");
    let lake = machine("lake-1", Lake, Approved, Some("10.0.0.11"));
    let after = values(
        &settings(),
        &worker,
        &[worker.clone(), pending, lake],
        &LakeReach::default(),
    );
    assert_eq!(after["QD_LAKE_NAME"], "lake-1");
    assert_eq!(after["QD_LAKE_GATE"], "lake-1:443");
    assert_eq!(after["QD_LAKE_WAREHOUSE"], "qd-lake");
    let no_core = values(
        &RoleSettings::default(),
        &worker,
        &[],
        &LakeReach::default(),
    );
    assert!(!no_core.contains_key("QD_CORE_NAME"));
}

#[test]
fn a_role_gets_the_provider_s_issuer_and_its_host_when_there_is_one() {
    use MachineRole::Lake;
    let lake = machine("lake-1", Lake, MachineState::Approved, Some("10.0.0.11"));
    let none = values(&settings(), &lake, &[], &LakeReach::default());
    assert!(!none.contains_key("QD_OIDC_ISSUER"));
    assert!(!none.contains_key("QD_OIDC_HOST"));
    let with = settings().with_oidc_issuer(Some("https://QD.example:8443/api".into()));
    let got = values(&with, &lake, &[], &LakeReach::default());
    assert_eq!(got["QD_OIDC_ISSUER"], "https://QD.example:8443/api");
    assert_eq!(got["QD_OIDC_HOST"], "qd.example");
    let blank = settings().with_oidc_issuer(Some(" ".into()));
    assert!(!values(&blank, &lake, &[], &LakeReach::default()).contains_key("QD_OIDC_ISSUER"));
}

#[test]
fn an_issuer_s_host_is_a_name_a_container_can_map() {
    assert_eq!(
        issuer_host("https://u@qd.example/api").as_deref(),
        Some("qd.example")
    );
    assert_eq!(
        issuer_host("https://10.0.0.10/api").as_deref(),
        Some("10.0.0.10")
    );
    assert_eq!(issuer_host("https://[::1]:443/api"), None);
    assert_eq!(issuer_host("qd.example/api"), None);
}

#[test]
fn hosts_are_the_other_live_machines_with_an_address() {
    use MachineRole::{Lake, TrinoWorker};
    use MachineState::{Approved, Pending, Retired};
    let worker = machine("worker-1", TrinoWorker, Approved, Some("10.0.0.12"));
    let all = [
        worker.clone(),
        machine("lake-1", Lake, Approved, Some("10.0.0.11")),
        machine("lake-2", Lake, Pending, None),
        machine("lake-old", Lake, Retired, Some("10.0.0.9")),
    ];
    assert_eq!(
        hosts(&worker, &all, &LakeReach::default()),
        [HostOut {
            names: vec!["lake-1".into(), "admin.lake-1".into()],
            address: "10.0.0.11".into(),
        }]
    );
}

#[test]
fn a_master_module_resolves_every_live_machine_but_the_master() {
    use MachineRole::{App, Lake, TrinoWorker};
    use MachineState::{Approved, Pending, Retired};
    let all = [
        machine("qd-master", App, Approved, Some("10.0.0.10")),
        machine("lake-1", Lake, Approved, Some("10.0.0.11")),
        machine("worker-1", TrinoWorker, Pending, Some("10.0.0.12")),
        machine("lake-2", Lake, Pending, None),
        machine("lake-old", Lake, Retired, Some("10.0.0.9")),
    ];
    let host = |names: &[&str], address: &str| HostOut {
        names: names.iter().map(|n| (*n).to_string()).collect(),
        address: address.into(),
    };
    assert_eq!(
        master_hosts(&all, &LakeReach::default()),
        [
            host(&["lake-1", "admin.lake-1"], "10.0.0.11"),
            host(&["worker-1"], "10.0.0.12"),
        ]
    );
    // The lake under DRBD: its stable names follow the lake, never a
    // machine (every lake machine's certificate carries them).
    let drbd = LakeReach {
        address: Some("10.0.0.50".into()),
        ..Default::default()
    };
    assert_eq!(
        master_hosts(&all, &drbd),
        [
            host(&["lake-1", "admin.lake-1"], "10.0.0.11"),
            host(&["worker-1"], "10.0.0.12"),
            host(&["qd-lake", "admin.qd-lake"], "10.0.0.50"),
        ]
    );
}

#[test]
fn the_lake_under_drbd_is_named_qd_lake() {
    let all = [machine(
        "lake-1",
        MachineRole::Lake,
        MachineState::Approved,
        Some("10.0.0.11"),
    )];
    let before = lake_values(&settings(), &all, &LakeReach::default()).unwrap();
    assert_eq!(before["QD_LAKE_NAME"], "lake-1");
    let drbd = LakeReach {
        address: Some("10.0.0.11".into()),
        ..Default::default()
    };
    let after = lake_values(&settings(), &all, &drbd).unwrap();
    assert_eq!(after["QD_LAKE_NAME"], "qd-lake");
    assert_eq!(after["QD_LAKE_GATE"], "qd-lake:443");
}
