//! `GET /updater/v1/modules/{name}/gates` (quality-sdk decision 0009,
//! amendment of 2026-11-30): for each machine role of an installed module,
//! the machine whose gate a route `via: gate` reaches. The agent writes
//! that route into Traefik's watched folder by the machine's address,
//! verified under its name; the core never names a module here.
//!
//! The role `lake` is the main lake's, wherever it is now (core decision
//! 0109): on a lake whose disk runs DRBD, the lake's stable name `qd-lake`
//! (every lake machine's certificate carries it) at the lake's address (its
//! floating address, else the machine holding it), so the route follows a
//! switch, a failover and the first machine's removal; otherwise the main
//! lake machine, which is the first `lake-replica` once no `lake` machine
//! is left.

use std::collections::BTreeMap;

use application::UpdatesService;
use auth_gateway::{Machine, MachineRole, MachineState};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Serialize;
use serde_json::json;

use crate::machines::role_values::LakeReach;
use crate::updater_v1::{refusal, unavailable, Caller};

/// A role's machine: its name, as its certificate carries it, and the
/// address the registry knows (ruling 106).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GateOut {
    pub name: String,
    pub address: String,
}

/// For each of `roles`, the first approved machine of that role by name
/// whose address is known; a role with none is left out. Draining,
/// pending and retired machines are not routed to. The role `lake` is the
/// main lake ([`main_lake_gate`]).
pub fn gates(roles: &[String], all: &[Machine], lake: &LakeReach) -> BTreeMap<String, GateOut> {
    let mut out = BTreeMap::new();
    for role in roles {
        if role == MachineRole::Lake.as_str() {
            if let Some(gate) = main_lake_gate(all, lake) {
                out.insert(role.clone(), gate);
            }
            continue;
        }
        let mut machines: Vec<&Machine> = all
            .iter()
            .filter(|m| m.role.as_str() == role && m.state == MachineState::Approved)
            .filter(|m| has_address(m))
            .collect();
        machines.sort_by(|a, b| a.name.cmp(&b.name));
        if let Some(m) = machines.first() {
            out.insert(role.clone(), gate_of(m));
        }
    }
    out
}

/// The main lake's gate: under DRBD the lake's stable name at the lake's
/// address now (`lake`); else the main lake machine
/// ([`application::main_lake_machine`]: the first `lake` machine, not a
/// pool's, or with none the first `lake-replica`), when its address is
/// known.
fn main_lake_gate(all: &[Machine], lake: &LakeReach) -> Option<GateOut> {
    let main = application::main_lake_machine(all)?;
    if let Some(address) = lake.address.as_deref().filter(|a| !a.trim().is_empty()) {
        return Some(GateOut {
            name: auth_gateway::LAKE_NAME.to_string(),
            address: address.to_string(),
        });
    }
    has_address(main).then(|| gate_of(main))
}

fn has_address(m: &Machine) -> bool {
    m.address.as_deref().is_some_and(|a| !a.trim().is_empty())
}

fn gate_of(m: &Machine) -> GateOut {
    GateOut {
        name: m.name.clone(),
        address: m.address.clone().unwrap_or_default(),
    }
}

/// `GET /updater/v1/modules/{name}/gates`: `{"roles": {role: {name,
/// address}}}` ([`gates`]). A module not installed is `404`.
pub(crate) async fn handler(
    State(updates): State<UpdatesService>,
    Extension(caller): Extension<Caller>,
    Path(name): Path<String>,
) -> Response {
    let installed = match updates.installed_modules().await {
        Ok(installed) => installed,
        Err(e) => {
            tracing::error!("updater/v1 gates: {e}");
            return unavailable();
        }
    };
    let Some(module) = installed.into_iter().find(|m| m.name == name) else {
        return refusal(
            StatusCode::NOT_FOUND,
            texts::tr!("api.updater.noSuchModule", name = name),
        );
    };
    let all = match caller.machines.list().await {
        Ok(all) => all,
        Err(e) => {
            tracing::error!("updater/v1 gates: {e:?}");
            return unavailable();
        }
    };
    let lake = match LakeReach::now(&caller.machines, &all).await {
        Ok(lake) => lake,
        Err(e) => {
            tracing::error!("updater/v1 gates: the lake's DRBD: {e:?}");
            return unavailable();
        }
    };
    let roles: Vec<String> = module.roles.iter().map(|r| r.name.clone()).collect();
    Json(json!({ "roles": gates(&roles, &all, &lake) })).into_response()
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use auth_gateway::MachineId;

    use super::*;

    fn machine(
        name: &str,
        role: MachineRole,
        state: MachineState,
        address: Option<&str>,
    ) -> Machine {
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

    #[test]
    fn each_role_gets_its_first_approved_machine_with_an_address() {
        use MachineRole::{Lake, LakeReplica, TrinoWorker};
        use MachineState::{Approved, Draining, Pending};
        let all = [
            machine("lake-2", Lake, Approved, Some("10.0.1.12")),
            machine("lake-0", Lake, Pending, Some("10.0.1.10")),
            machine("lake-1", Lake, Approved, Some("10.0.1.11")),
            machine("lake-a", Lake, Approved, None),
            machine("replica-1", LakeReplica, Draining, Some("10.0.2.11")),
            machine("worker-1", TrinoWorker, Approved, Some("10.0.3.11")),
        ];
        let roles = ["lake".to_string(), "lake-replica".to_string()];
        let got = gates(&roles, &all, &LakeReach::default());
        assert_eq!(
            got["lake"],
            GateOut {
                name: "lake-1".into(),
                address: "10.0.1.11".into()
            }
        );
        assert!(
            !got.contains_key("lake-replica"),
            "a draining machine is not routed to"
        );
        assert_eq!(got.len(), 1);
        assert!(gates(&[], &all, &LakeReach::default()).is_empty());
    }

    #[test]
    fn the_lake_role_follows_the_lake_on_drbd() {
        use MachineRole::{Lake, LakeReplica};
        use MachineState::Approved;
        let all = [
            machine("lake-1", Lake, Approved, Some("10.0.1.11")),
            machine("lake-2", LakeReplica, Approved, Some("10.0.1.12")),
        ];
        let lake = LakeReach {
            address: Some("10.0.1.12".into()),
            ..Default::default()
        };
        let got = gates(&["lake".to_string()], &all, &lake);
        assert_eq!(
            got["lake"],
            GateOut {
                name: "qd-lake".into(),
                address: "10.0.1.12".into()
            },
            "the holder's address under the lake's stable name"
        );
    }

    #[test]
    fn with_no_lake_machine_the_first_replica_is_the_main_lake() {
        use MachineRole::{Lake, LakeReplica};
        use MachineState::{Approved, Retired};
        let all = [
            machine("lake-1", Lake, Retired, Some("10.0.1.11")),
            machine("lake-3", LakeReplica, Approved, Some("10.0.1.13")),
            machine("lake-2", LakeReplica, Approved, Some("10.0.1.12")),
        ];
        let got = gates(&["lake".to_string()], &all, &LakeReach::default());
        assert_eq!(got["lake"].name, "lake-2");
        let drbd = LakeReach {
            address: Some("10.0.1.20".into()),
            ..Default::default()
        };
        let got = gates(&["lake".to_string()], &all, &drbd);
        assert_eq!(got["lake"].name, "qd-lake");
        assert_eq!(got["lake"].address, "10.0.1.20");
        assert!(
            gates(&["lake".to_string()], &all[..1], &drbd).is_empty(),
            "no lake machine left at all: no route"
        );
    }

    #[test]
    fn a_pool_machine_is_never_the_main_lake() {
        use MachineRole::Lake;
        use MachineState::Approved;
        let mut pool = machine("lake-0", Lake, Approved, Some("10.0.1.10"));
        pool.pool = Some("pool-2".into());
        let all = [pool, machine("lake-1", Lake, Approved, Some("10.0.1.11"))];
        let got = gates(&["lake".to_string()], &all, &LakeReach::default());
        assert_eq!(got["lake"].name, "lake-1");
    }
}
