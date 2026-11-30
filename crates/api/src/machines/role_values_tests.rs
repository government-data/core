use std::time::SystemTime;

use auth_gateway::{Machine, MachineId, MachineRole, MachineState};

use super::{hosts, values, HostOut, RoleSettings};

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
    }
}

fn settings() -> RoleSettings {
    RoleSettings {
        core_name: Some("qd-master".into()),
        warehouse: "qd-tenant-1".into(),
    }
}

#[test]
fn a_role_gets_the_core_s_names_and_the_lake_once_one_is_approved() {
    use MachineRole::{Lake, TrinoWorker};
    use MachineState::{Approved, Pending};
    let worker = machine("worker-1", TrinoWorker, Approved, Some("10.0.0.12"));
    let pending = machine("lake-0", Lake, Pending, None);
    let before = values(&settings(), &worker, &[worker.clone(), pending.clone()]);
    assert_eq!(before["QD_MACHINE_NAME"], "worker-1");
    assert_eq!(before["QD_CORE_NAME"], "qd-master");
    assert_eq!(
        before["QD_LAKE_CHECK_URL"],
        "https://lakegate.qd-master/api/internal/machines/lake/check"
    );
    assert!(!before.contains_key("QD_LAKE_NAME"), "no lake approved yet");
    let lake = machine("lake-1", Lake, Approved, Some("10.0.0.11"));
    let after = values(&settings(), &worker, &[worker.clone(), pending, lake]);
    assert_eq!(after["QD_LAKE_NAME"], "lake-1");
    assert_eq!(after["QD_LAKE_GATE"], "lake-1:443");
    assert_eq!(after["QD_LAKE_WAREHOUSE"], "qd-tenant-1");
    let no_core = values(&RoleSettings::default(), &worker, &[]);
    assert!(!no_core.contains_key("QD_CORE_NAME"));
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
        hosts(&worker, &all),
        [HostOut {
            names: vec!["lake-1".into(), "admin.lake-1".into()],
            address: "10.0.0.11".into(),
        }]
    );
}
