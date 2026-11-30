//! The backup of a role's critical volume before an update (quality-sdk
//! decision 0020): the update agent asks for it by the master's backup id
//! (`POST /updater/v1/modules/{module}/role-backups`), each approved
//! machine of the role sees it (`GET /internal/machines/role-backups`, asked
//! every minute), dumps the volume on
//! its own disk and reports (`PUT /internal/machines/role-backups/…`), and
//! the agent reads the outcome (`GET …/role-backups/{id}`): checked only
//! when every approved machine of the volume's roles reports checked. A
//! volume named for several roles (a lake's, of `lake` and `lake-replica`)
//! is held by the machines of those that have one; with none, it fails.
//!
//! **In memory**, as the role secrets: one request per module, the newest;
//! asked again with the same id it is the same request (its reports kept);
//! a new id replaces it. The agent asks again after an API restart. Nothing
//! here is data: names, sizes and digests.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use super::{UpdatesError, UpdatesService};

/// The most volumes one request names.
const MAX_VOLUMES: usize = 16;

/// A role's critical volume, as the module's manifest names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleVolume {
    pub role: String,
    pub service: String,
    /// Where the service mounts it (`/data`).
    pub path: String,
    pub volume: String,
}

/// One volume dumped and read back by a machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DumpedVolume {
    pub volume: String,
    pub bytes: u64,
    /// Of the archive, lowercase hex.
    pub sha256: String,
}

/// What a machine reports of its dump.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeDump {
    Checked(Vec<DumpedVolume>),
    /// Why, as the machine says it: never data.
    Failed(String),
}

/// A request a machine has still to dump.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingRoleBackup {
    pub module: String,
    pub id: String,
    /// Only the volumes of the machine's role.
    pub volumes: Vec<RoleVolume>,
}

/// Where a request stands for the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoleBackupState {
    Pending,
    Checked,
    Failed,
}

/// The outcome the agent reads: the state and each machine's report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleBackup {
    pub state: RoleBackupState,
    /// Every machine that must report, by name; `None` until it does.
    pub machines: Vec<(String, Option<NodeDump>)>,
    /// Why it failed when no machine says (no approved machine of a role).
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
struct Request {
    id: String,
    volumes: Vec<RoleVolume>,
    /// Machine name → its report.
    reports: BTreeMap<String, NodeDump>,
}

/// The requests held, shared by every clone of the service.
#[derive(Default, Clone)]
pub(super) struct Held(Arc<RwLock<BTreeMap<String, Request>>>);

impl UpdatesService {
    /// Ask the machines of `module`'s roles to dump `volumes` under `id`.
    /// The same id again changes nothing.
    pub async fn request_role_backup(
        &self,
        module: &str,
        id: &str,
        volumes: Vec<RoleVolume>,
    ) -> Result<(), UpdatesError> {
        let invalid = |field, why: &str| Err(UpdatesError::Invalid(field, why.to_string()));
        if !name(id) {
            return invalid("id", "an id of letters, digits, «.», «_» or «-»");
        }
        if volumes.is_empty() || volumes.len() > MAX_VOLUMES {
            return invalid("volumes", "between 1 and 16 volumes");
        }
        let installed = self
            .store
            .modules()
            .await
            .map_err(UpdatesError::Unavailable)?;
        let Some(declared) = installed.iter().find(|m| m.name == module) else {
            let why = texts::tr!("app.updates.roleSecrets.notInstalled", name = module);
            return Err(UpdatesError::Invalid("module", why));
        };
        for v in &volumes {
            let listed = declared
                .roles
                .iter()
                .any(|r| r.name == v.role && !r.every_machine && r.services.contains(&v.service));
            if !listed {
                return invalid(
                    "volumes",
                    "a volume of a service no role of the module lists",
                );
            }
            if !name(&v.volume) || !v.path.starts_with('/') || v.path.contains("..") {
                return invalid("volumes", "a volume's name or path is not valid");
            }
        }
        let mut held = self
            .role_backups
            .0
            .write()
            .unwrap_or_else(|p| p.into_inner());
        if held
            .get(module)
            .is_some_and(|r| r.id == id && r.volumes == volumes)
        {
            return Ok(());
        }
        let request = Request {
            id: id.to_string(),
            volumes,
            reports: BTreeMap::new(),
        };
        held.insert(module.to_string(), request);
        Ok(())
    }

    /// The requests `machine`, of `role`, has not reported yet.
    pub fn pending_role_backups(&self, machine: &str, role: &str) -> Vec<PendingRoleBackup> {
        let held = self
            .role_backups
            .0
            .read()
            .unwrap_or_else(|p| p.into_inner());
        held.iter()
            .filter(|(_, r)| !r.reports.contains_key(machine))
            .filter_map(|(module, r)| {
                let volumes: Vec<RoleVolume> = r
                    .volumes
                    .iter()
                    .filter(|v| v.role == role)
                    .cloned()
                    .collect();
                (!volumes.is_empty()).then(|| PendingRoleBackup {
                    module: module.clone(),
                    id: r.id.clone(),
                    volumes,
                })
            })
            .collect()
    }

    /// `machine`, of `role`, reports its dump of `module`'s request `id`.
    /// `false` when there is no such request for its role (an old id).
    pub fn report_role_backup(
        &self,
        machine: &str,
        role: &str,
        module: &str,
        id: &str,
        dump: NodeDump,
    ) -> bool {
        let mut held = self
            .role_backups
            .0
            .write()
            .unwrap_or_else(|p| p.into_inner());
        match held.get_mut(module) {
            Some(r) if r.id == id && r.volumes.iter().any(|v| v.role == role) => {
                r.reports.insert(machine.to_string(), dump);
                true
            }
            _ => false,
        }
    }

    /// Where `module`'s request `id` stands, given the approved machines
    /// by `(name, role)`; `None` when it is not the request held.
    pub fn role_backup(
        &self,
        module: &str,
        id: &str,
        approved: &[(String, String)],
    ) -> Option<RoleBackup> {
        let held = self
            .role_backups
            .0
            .read()
            .unwrap_or_else(|p| p.into_inner());
        let r = held.get(module).filter(|r| r.id == id)?;
        let mut machines: Vec<(String, Option<NodeDump>)> = Vec::new();
        for (volume, roles) in by_volume(&r.volumes) {
            let holders: Vec<_> = approved
                .iter()
                .filter(|(_, rl)| roles.contains(&rl))
                .collect();
            if holders.is_empty() {
                let roles: Vec<&str> = roles.iter().map(|r| r.as_str()).collect();
                let why = format!(
                    "no approved machine of role {} holds {volume}",
                    roles.join(" or ")
                );
                return Some(RoleBackup {
                    state: RoleBackupState::Failed,
                    machines,
                    error: Some(why),
                });
            }
            for (machine, _) in holders {
                if !machines.iter().any(|(m, _)| m == machine) {
                    machines.push((machine.clone(), r.reports.get(machine).cloned()));
                }
            }
        }
        let state = if machines
            .iter()
            .any(|(_, d)| matches!(d, Some(NodeDump::Failed(_))))
        {
            RoleBackupState::Failed
        } else if machines.iter().all(|(_, d)| d.is_some()) {
            RoleBackupState::Checked
        } else {
            RoleBackupState::Pending
        };
        Some(RoleBackup {
            state,
            machines,
            error: None,
        })
    }
}

/// Each volume a request names with the roles whose service mounts it (a
/// lake's volume is of `lake` and `lake-replica`): it is held by the
/// approved machines of any of them.
fn by_volume(volumes: &[RoleVolume]) -> Vec<(&String, Vec<&String>)> {
    let mut out: Vec<(&String, Vec<&String>)> = Vec::new();
    for v in volumes {
        match out.iter_mut().find(|(name, _)| *name == &v.volume) {
            Some((_, roles)) => roles.push(&v.role),
            None => out.push((&v.volume, vec![&v.role])),
        }
    }
    out
}

/// `[A-Za-z0-9._-]`, 1 to 64, not starting with `.`.
fn name(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && !s.starts_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

#[cfg(test)]
#[path = "role_backups_tests.rs"]
mod tests;
