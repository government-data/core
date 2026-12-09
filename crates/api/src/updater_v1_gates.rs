//! `GET /updater/v1/modules/{name}/gates` (quality-sdk decision 0009,
//! amendment of 2026-11-30): for each machine role of an installed module,
//! the machine whose gate a route `via: gate` reaches. The agent writes
//! that route into Traefik's watched folder by the machine's address,
//! verified under its name; the core never names a module here.

use std::collections::BTreeMap;

use application::UpdatesService;
use auth_gateway::{Machine, MachineState};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Serialize;
use serde_json::json;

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
/// pending and retired machines are not routed to.
pub fn gates(roles: &[String], all: &[Machine]) -> BTreeMap<String, GateOut> {
    let mut out = BTreeMap::new();
    for role in roles {
        let mut machines: Vec<&Machine> = all
            .iter()
            .filter(|m| m.role.as_str() == role && m.state == MachineState::Approved)
            .filter(|m| m.address.as_deref().is_some_and(|a| !a.trim().is_empty()))
            .collect();
        machines.sort_by(|a, b| a.name.cmp(&b.name));
        if let Some(m) = machines.first() {
            let address = m.address.clone().unwrap_or_default();
            out.insert(
                role.clone(),
                GateOut {
                    name: m.name.clone(),
                    address,
                },
            );
        }
    }
    out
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
    let roles: Vec<String> = module.roles.iter().map(|r| r.name.clone()).collect();
    Json(json!({ "roles": gates(&roles, &all) })).into_response()
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use auth_gateway::{MachineId, MachineRole};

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
        let got = gates(&roles, &all);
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
        assert!(gates(&[], &all).is_empty());
    }
}
