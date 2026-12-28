//! A release reaching the joined machines (gap 5 of the update tests,
//! 2026-12-09): each machine's node agent asks every minute for its role's
//! **revision** (`GET /internal/machines/role-state`), one value standing
//! for everything the registry hands its role but the token (images,
//! modules, versions, files, values, secrets); when it is not the one it
//! runs it takes the role again (the registry's round) and brings its
//! services up, then reports what it runs and how each module is
//! (`PUT /internal/machines/role-state`), again every minute. The update
//! agent reads where each machine stands (`GET /updater/v1/machines/
//! rollout`) and does not say Updated until every one runs the new
//! revision healthy.
//!
//! **In memory**, as the role backups: a report is answered again within a
//! minute after an API restart. A machine whose node agent asks for the
//! role backups but never for its revision runs a node agent older than
//! this core ([`Rollout::Legacy`]): it takes a release at its registry
//! round, hours later.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use chrono::{DateTime, Duration, Utc};
use sha2::{Digest, Sha256};

use super::{RoleModule, UpdatesService};

/// How long a machine's last call stands for it being there: three of
/// its minute rounds.
pub const STALE: Duration = Duration::minutes(3);

/// The longest detail taken from a machine.
const MAX_DETAIL: usize = 512;
/// The most of a module's failing containers' last lines taken from a
/// machine (its end kept).
const MAX_LOGS: usize = 4096;

/// The revision of what a machine of a role runs: a SHA-256 over the
/// images and every module's name, version, services, files, values, uid
/// and secrets (their values hashed with the rest, never kept).
pub(super) fn revision(images: &[String], modules: &[RoleModule]) -> String {
    let mut hash = Sha256::new();
    let mut add = |part: &str| {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    };
    for image in images {
        add(image);
    }
    for m in modules {
        add("module");
        add(&m.name);
        add(&m.version);
        m.services.iter().for_each(|s| add(s));
        for f in &m.files {
            add(&f.path);
            add(&f.sha256);
            add(if f.is_executable() { "x" } else { "-" });
        }
        for (k, v) in &m.env {
            add(k);
            add(v);
        }
        for (k, v) in &m.secrets.0 {
            add(k);
            add(v);
        }
        add(&m.uid.map(|u| u.to_string()).unwrap_or_default());
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// How one module runs on a machine, as its node agent says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleRun {
    pub name: String,
    /// `healthy`, `starting` or `unhealthy`.
    pub state: String,
    /// What is wrong, as the machine says it (container states: no data).
    pub detail: Option<String>,
    /// When it is not healthy, its failing containers' last lines, as the
    /// machine read them (bounded and masked there; gap 8 of the update
    /// tests): what the update's outcome quotes.
    pub logs: Option<String>,
}

/// A machine's report: the revision it last brought up and its modules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleReport {
    pub revision: String,
    pub modules: Vec<ModuleRun>,
    /// What its node agent says of itself; `None` from one older than
    /// this (gap 6 of the update tests).
    pub node: Option<NodeReport>,
    /// Its clock against the core's when the report arrived; `None` from a
    /// node agent that does not send it.
    pub clock: Option<ClockReport>,
}

/// A machine's clock as its report showed it (2026-12-24: a lake machine
/// ~70 s behind made an Iceberg table unreadable for good).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockReport {
    /// The machine's clock minus the core's (the master's), in
    /// milliseconds, when the report arrived: negative when it is behind.
    /// Includes the report's trip, a few milliseconds.
    pub offset_ms: i64,
    /// Whether its time service says it is synchronised; `None` when it
    /// does not say (no `timedatectl`).
    pub synchronized: Option<bool>,
}

impl ClockReport {
    /// From the machine's clock when it sent the report (`sent_ms`, Unix
    /// milliseconds) and the core's when it arrived.
    pub fn at(sent_ms: i64, arrived: DateTime<Utc>, synchronized: Option<bool>) -> Self {
        Self {
            offset_ms: sent_ms.saturating_sub(arrived.timestamp_millis()),
            synchronized,
        }
    }
}

/// A machine's qd-node, as it says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeReport {
    pub version: String,
    pub sha256: String,
    /// It replaces itself with the qd-node the core offers.
    pub self_update: bool,
    /// The qd-node the core offered that did not take over there (it runs
    /// the previous one again): its SHA-256 and why.
    pub failed: Option<(String, String)>,
}

#[derive(Debug, Clone)]
struct Seen {
    /// Its last `GET …/role-state`: a node agent that reports.
    asked: Option<DateTime<Utc>>,
    /// Its last call of any kind (the role backups' every minute).
    called: Option<DateTime<Utc>>,
    report: Option<(RoleReport, DateTime<Utc>)>,
}

/// The machines' calls and reports, shared by every clone of the service.
#[derive(Default, Clone)]
pub(super) struct Held(Arc<RwLock<BTreeMap<String, Seen>>>);

/// Where a machine stands against its role's revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rollout {
    /// It runs the revision and every module is healthy.
    Current,
    /// It has not brought the revision up yet, or a module is starting.
    Updating,
    /// It brought the revision up and a module is not healthy: why.
    Failed(String),
    /// Its node agent calls but does not report: older than this core.
    Legacy,
    /// No call in [`STALE`].
    Offline,
}

/// One machine for the update agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineRollout {
    pub name: String,
    pub role: String,
    /// An approved machine must follow; a draining one only tells.
    pub required: bool,
    pub state: Rollout,
    /// The revision its role should run.
    pub revision: String,
    /// The one it reported last, if any.
    pub reported: Option<String>,
    /// When it failed: its unhealthy modules' containers' last lines.
    pub logs: Option<String>,
    /// Its qd-node as it reported it (`None`: one that does not say).
    pub node: Option<NodeReport>,
    /// Its clock in its last report, and when that came; `None` when it
    /// never said.
    pub clock: Option<(ClockReport, DateTime<Utc>)>,
}

/// A machine to look at: its name, role and whether it must follow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RolloutMachine {
    pub name: String,
    pub role: String,
    pub required: bool,
    /// A lake machine's own values that its revision covers (the lake's
    /// pools, a move under way: [`crate::machine_revision`]), as its
    /// role-state answer gives them; empty for any other machine.
    pub values: BTreeMap<String, String>,
}

impl UpdatesService {
    /// The revision a machine of `role` should run; `None` when no
    /// installed module declares the role.
    pub async fn role_revision(&self, role: &str) -> Result<Option<String>, String> {
        let modules = self
            .role_modules(role)
            .await
            .map_err(|e| format!("{e:?}"))?;
        Ok(modules.map(|(images, modules)| revision(&images, &modules)))
    }

    /// `machine` called the core (any of its rounds).
    pub fn machine_called(&self, machine: &str) {
        self.seen(machine, |s, now| s.called = Some(now));
    }

    /// `machine` asked for its role's revision.
    pub fn machine_asked(&self, machine: &str) {
        self.seen(machine, |s, now| {
            s.asked = Some(now);
            s.called = Some(now);
        });
    }

    /// `machine` reports what it runs.
    pub fn report_role_state(&self, machine: &str, mut report: RoleReport) {
        for m in &mut report.modules {
            if let Some(d) = m.detail.as_mut() {
                if d.len() > MAX_DETAIL {
                    let mut end = MAX_DETAIL;
                    while !d.is_char_boundary(end) {
                        end -= 1;
                    }
                    d.truncate(end);
                }
            }
            if let Some(l) = m.logs.as_mut() {
                if l.len() > MAX_LOGS {
                    let mut start = l.len() - MAX_LOGS;
                    while !l.is_char_boundary(start) {
                        start += 1;
                    }
                    *l = format!("…{}", &l[start..]);
                }
            }
        }
        self.seen(machine, |s, now| {
            s.asked = Some(now);
            s.called = Some(now);
            s.report = Some((report, now));
        });
    }

    fn seen(&self, machine: &str, f: impl FnOnce(&mut Seen, DateTime<Utc>)) {
        let mut held = self
            .role_rollout
            .0
            .write()
            .unwrap_or_else(|p| p.into_inner());
        let seen = held.entry(machine.to_string()).or_insert(Seen {
            asked: None,
            called: None,
            report: None,
        });
        f(seen, Utc::now());
    }

    /// Every machine's clock from its report of the last [`STALE`]
    /// minutes, by name: the API's metrics (`qd_machine_clock_*`).
    pub fn clocks(&self) -> Vec<(String, ClockReport)> {
        let now = Utc::now();
        self.role_rollout
            .0
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .filter_map(|(name, s)| {
                let (r, at) = s.report.as_ref()?;
                let clock = r.clock?;
                (now - *at <= STALE).then(|| (name.clone(), clock))
            })
            .collect()
    }

    /// Where each of `machines` stands; a machine whose role no installed
    /// module declares is left out. `offered_node`, the SHA-256 of the
    /// qd-node this core serves: a machine whose qd-node replaces itself
    /// is not current until it runs that one (gap 6 of the update tests),
    /// and failed when that one did not take over there.
    pub async fn rollout(
        &self,
        machines: &[RolloutMachine],
        offered_node: Option<&str>,
    ) -> Result<Vec<MachineRollout>, String> {
        let mut revisions: BTreeMap<String, Option<(String, Vec<String>)>> = BTreeMap::new();
        let mut out = Vec::new();
        let now = Utc::now();
        for m in machines {
            if !revisions.contains_key(&m.role) {
                let r = self
                    .role_modules(&m.role)
                    .await
                    .map_err(|e| format!("{e:?}"))?
                    .map(|(images, modules)| {
                        let names = modules.iter().map(|m| m.name.clone()).collect();
                        (revision(&images, &modules), names)
                    });
                revisions.insert(m.role.clone(), r);
            }
            let Some(Some((revision, expected))) = revisions.get(&m.role).cloned() else {
                continue;
            };
            // What this machine's role-state answer gives it: a lake
            // machine's revision covers its pools' values, so four nodes
            // of a pool each run their own (seen on the dev VMs: a pool's
            // machines never counted as current and every update after the
            // move went back).
            let revision = crate::machine_revision(&revision, &m.values);
            let seen = self
                .role_rollout
                .0
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .get(&m.name)
                .cloned();
            let (state, reported) = stand(seen.as_ref(), &revision, &expected, now);
            let node = seen
                .as_ref()
                .and_then(|s| s.report.as_ref())
                .and_then(|(r, _)| r.node.clone());
            let clock = seen
                .as_ref()
                .and_then(|s| s.report.as_ref())
                .and_then(|(r, at)| r.clock.map(|c| (c, *at)));
            let state = follows_node(state, node.as_ref(), offered_node);
            let logs = match &state {
                Rollout::Failed(_) => failed_logs(seen.as_ref()),
                _ => None,
            };
            out.push(MachineRollout {
                name: m.name.clone(),
                role: m.role.clone(),
                required: m.required,
                state,
                revision,
                reported,
                logs,
                node,
                clock,
            });
        }
        Ok(out)
    }
}

/// `state` once the machine's qd-node is looked at: one that replaces
/// itself and does not run the offered qd-node yet is still updating; one
/// whose replacement by the offered qd-node did not take over has failed.
/// A qd-node that does not replace itself (or says nothing) is not waited
/// for: it is replaced by hand.
fn follows_node(state: Rollout, node: Option<&NodeReport>, offered: Option<&str>) -> Rollout {
    let (Some(node), Some(offered)) = (node, offered) else {
        return state;
    };
    if matches!(state, Rollout::Legacy | Rollout::Offline) {
        return state;
    }
    if node.sha256 == offered || !node.self_update {
        return state;
    }
    if let Some((sha, why)) = &node.failed {
        if sha == offered {
            let short = offered.get(..12).unwrap_or(offered);
            return Rollout::Failed(format!(
                "its qd-node did not take the core's ({short}): {why}; it runs qd-node {} again",
                node.version
            ));
        }
    }
    match state {
        Rollout::Current => Rollout::Updating,
        other => other,
    }
}

/// The last lines a machine reported for its modules that are not healthy.
fn failed_logs(seen: Option<&Seen>) -> Option<String> {
    let (report, _) = seen?.report.as_ref()?;
    let blocks: Vec<&str> = report
        .modules
        .iter()
        .filter(|m| m.state == "unhealthy")
        .filter_map(|m| m.logs.as_deref())
        .filter(|l| !l.trim().is_empty())
        .collect();
    (!blocks.is_empty()).then(|| blocks.join("\n\n"))
}

/// Where a machine `seen` so stands against `revision` at `now`; every
/// module of `expected` (what its role hands) must be in its report: one
/// that is not runs nowhere there, whatever the revision says.
fn stand(
    seen: Option<&Seen>,
    revision: &str,
    expected: &[String],
    now: DateTime<Utc>,
) -> (Rollout, Option<String>) {
    let fresh = |t: Option<DateTime<Utc>>| t.is_some_and(|t| now - t <= STALE);
    let Some(seen) = seen else {
        return (Rollout::Offline, None);
    };
    let reported = seen.report.as_ref().map(|(r, _)| r.revision.clone());
    if !fresh(seen.asked) {
        let state = if fresh(seen.called) {
            Rollout::Legacy
        } else {
            Rollout::Offline
        };
        return (state, reported);
    }
    let Some((report, _)) = seen.report.as_ref().filter(|(r, _)| r.revision == revision) else {
        return (Rollout::Updating, reported);
    };
    let mut sick: Vec<String> = report
        .modules
        .iter()
        .filter(|m| m.state != "healthy" && m.state != "starting")
        .map(|m| match &m.detail {
            Some(d) => format!("{}: {d}", m.name),
            None => format!("{} is {}", m.name, m.state),
        })
        .collect();
    sick.extend(
        expected
            .iter()
            .filter(|e| !report.modules.iter().any(|m| &m.name == *e))
            .map(|e| format!("{e} is not running there")),
    );
    let state = if !sick.is_empty() {
        Rollout::Failed(sick.join("; "))
    } else if report.modules.iter().any(|m| m.state == "starting") {
        Rollout::Updating
    } else {
        Rollout::Current
    };
    (state, reported)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(asked: i64, called: i64, report: Option<(&str, &[(&str, &str)])>) -> Seen {
        let now = Utc::now();
        let at = |m: i64| (m >= 0).then(|| now - Duration::minutes(m));
        Seen {
            asked: at(asked),
            called: at(called),
            report: report.map(|(revision, modules)| {
                (
                    RoleReport {
                        clock: None,
                        revision: revision.into(),
                        node: None,
                        modules: modules
                            .iter()
                            .map(|(name, state)| ModuleRun {
                                name: (*name).into(),
                                state: (*state).into(),
                                detail: None,
                                logs: None,
                            })
                            .collect(),
                    },
                    now,
                )
            }),
        }
    }

    #[test]
    fn a_machine_stands_by_its_calls_and_its_report() {
        let now = Utc::now();
        let expected = ["lake-rustfs".to_string()];
        let s = |seen: Option<Seen>| stand(seen.as_ref(), "r2", &expected, now).0;
        assert_eq!(s(None), Rollout::Offline, "never called");
        assert_eq!(s(Some(seen(-1, 10, None))), Rollout::Offline, "silent");
        assert_eq!(
            s(Some(seen(-1, 1, None))),
            Rollout::Legacy,
            "calls, never asks"
        );
        assert_eq!(
            s(Some(seen(1, 1, None))),
            Rollout::Updating,
            "asks, no report"
        );
        let old = [("lake-rustfs", "healthy")];
        assert_eq!(s(Some(seen(1, 1, Some(("r1", &old))))), Rollout::Updating);
        assert_eq!(s(Some(seen(1, 1, Some(("r2", &old))))), Rollout::Current);
        let starting = [("lake-rustfs", "starting")];
        assert_eq!(
            s(Some(seen(1, 1, Some(("r2", &starting))))),
            Rollout::Updating
        );
        let sick = [("lake-rustfs", "unhealthy"), ("x", "healthy")];
        assert_eq!(
            s(Some(seen(1, 1, Some(("r2", &sick))))),
            Rollout::Failed("lake-rustfs is unhealthy".into())
        );
        assert_eq!(s(Some(seen(5, 5, Some(("r2", &old))))), Rollout::Offline);
        let without = [("observability", "healthy")];
        assert_eq!(
            s(Some(seen(1, 1, Some(("r2", &without))))),
            Rollout::Failed("lake-rustfs is not running there".into()),
            "a handed module missing from the report"
        );
    }

    #[tokio::test]
    async fn the_revision_follows_what_the_role_runs_and_leaves_other_roles_out() {
        use crate::updates::module_roles::tests::role;
        use crate::updates::tests::MemoryMaintenance;
        let service = UpdatesService::new(Arc::new(MemoryMaintenance::default()));
        let module = |version: &str| -> crate::updates::InstalledModule {
            serde_json::from_value(serde_json::json!({
                "name": "lake-rustfs", "version": version, "roles": [role("lake")]
            }))
            .unwrap()
        };
        service.set_modules(vec![module("1.0.0")]).await.unwrap();
        let first = service.role_revision("lake").await.unwrap().unwrap();
        assert_eq!(service.role_revision("trino-worker").await.unwrap(), None);
        service.set_modules(vec![module("1.0.1")]).await.unwrap();
        let second = service.role_revision("lake").await.unwrap().unwrap();
        assert_ne!(first, second);
        let machines = [
            RolloutMachine {
                name: "lake-1".into(),
                role: "lake".into(),
                required: true,
                values: BTreeMap::new(),
            },
            RolloutMachine {
                name: "w".into(),
                role: "trino-worker".into(),
                required: true,
                values: BTreeMap::new(),
            },
        ];
        service.machine_asked("lake-1");
        service.report_role_state(
            "lake-1",
            RoleReport {
                clock: None,
                revision: second.clone(),
                node: None,
                modules: vec![ModuleRun {
                    name: "lake-rustfs".into(),
                    state: "healthy".into(),
                    detail: None,
                    logs: None,
                }],
            },
        );
        let out = service.rollout(&machines, None).await.unwrap();
        assert_eq!(out.len(), 1, "no module declares trino-worker");
        assert_eq!(out[0].state, Rollout::Current);
        assert_eq!(out[0].reported.as_deref(), Some(second.as_str()));
        service.set_modules(vec![module("1.0.0")]).await.unwrap();
        let out = service.rollout(&machines, None).await.unwrap();
        assert_eq!(
            out[0].state,
            Rollout::Updating,
            "going back: a new revision"
        );
        assert_eq!(out[0].revision, first);
    }

    #[tokio::test]
    async fn a_lake_machine_is_current_on_the_revision_its_pools_values_give_it() {
        use crate::updates::module_roles::tests::role;
        use crate::updates::tests::MemoryMaintenance;
        let service = UpdatesService::new(Arc::new(MemoryMaintenance::default()));
        let module: crate::updates::InstalledModule = serde_json::from_value(serde_json::json!({
            "name": "lake-rustfs", "version": "1.0.0", "roles": [role("lake")]
        }))
        .unwrap();
        service.set_modules(vec![module]).await.unwrap();
        let revision = service.role_revision("lake").await.unwrap().unwrap();
        let values: BTreeMap<String, String> =
            [("QD_LAKE_POOLS".to_string(), "pool-1:a b c d".to_string())].into();
        let own = crate::machine_revision(&revision, &values);
        assert_ne!(own, revision);
        let machines = [RolloutMachine {
            name: "lake-p1".into(),
            role: "lake".into(),
            required: true,
            values,
        }];
        let report = |revision: &str| RoleReport {
            clock: None,
            revision: revision.to_string(),
            node: None,
            modules: vec![ModuleRun {
                name: "lake-rustfs".into(),
                state: "healthy".into(),
                detail: None,
                logs: None,
            }],
        };
        service.machine_asked("lake-p1");
        service.report_role_state("lake-p1", report(&revision));
        let out = service.rollout(&machines, None).await.unwrap();
        assert_eq!(
            out[0].state,
            Rollout::Updating,
            "the role's alone is not its own"
        );
        service.report_role_state("lake-p1", report(&own));
        let out = service.rollout(&machines, None).await.unwrap();
        assert_eq!(out[0].state, Rollout::Current);
        assert_eq!(out[0].revision, own);
    }

    #[tokio::test]
    async fn a_failed_machine_s_logs_are_handed_bounded_at_their_end() {
        use crate::updates::module_roles::tests::role;
        use crate::updates::tests::MemoryMaintenance;
        let service = UpdatesService::new(Arc::new(MemoryMaintenance::default()));
        let module: crate::updates::InstalledModule = serde_json::from_value(serde_json::json!({
            "name": "lake-rustfs", "version": "1.0.0", "roles": [role("lake")]
        }))
        .unwrap();
        service.set_modules(vec![module]).await.unwrap();
        let revision = service.role_revision("lake").await.unwrap().unwrap();
        let machines = [RolloutMachine {
            name: "lake-1".into(),
            role: "lake".into(),
            required: true,
            values: BTreeMap::new(),
        }];
        let long = format!(
            "Last lines of lake-rustfs-gate-1 (restarting):\n{}end",
            "x".repeat(5000)
        );
        service.machine_asked("lake-1");
        service.report_role_state(
            "lake-1",
            RoleReport {
                clock: None,
                revision,
                node: None,
                modules: vec![
                    ModuleRun {
                        name: "lake-rustfs".into(),
                        state: "unhealthy".into(),
                        detail: Some("gate is restarting".into()),
                        logs: Some(long),
                    },
                    ModuleRun {
                        name: "other".into(),
                        state: "healthy".into(),
                        detail: None,
                        logs: Some("not read".into()),
                    },
                ],
            },
        );
        let out = service.rollout(&machines, None).await.unwrap();
        assert_eq!(
            out[0].state,
            Rollout::Failed("lake-rustfs: gate is restarting".into())
        );
        let logs = out[0].logs.as_deref().unwrap();
        assert!(
            logs.starts_with('…') && logs.ends_with("xend"),
            "its end kept"
        );
        assert_eq!(logs.len(), MAX_LOGS + '…'.len_utf8());
        assert!(
            !logs.contains("not read"),
            "a healthy module's lines are not"
        );
    }
}

#[cfg(test)]
mod node_tests {
    use super::*;

    fn node(sha: &str, self_update: bool, failed: Option<&str>) -> NodeReport {
        NodeReport {
            version: "0.1.0".into(),
            sha256: sha.into(),
            self_update,
            failed: failed.map(|f| {
                (
                    f.into(),
                    "it started 2 times without saying it was ready".into(),
                )
            }),
        }
    }

    #[test]
    fn a_qd_node_that_replaces_itself_is_waited_for_until_it_runs_the_offered_one() {
        let f = |state, n: Option<NodeReport>, offered| follows_node(state, n.as_ref(), offered);
        let offered = Some("b".repeat(64));
        let o = offered.as_deref();
        let b = "b".repeat(64);
        assert_eq!(
            f(Rollout::Current, Some(node(&b, true, None)), o),
            Rollout::Current
        );
        assert_eq!(
            f(Rollout::Current, Some(node("a", true, None)), o),
            Rollout::Updating
        );
        assert_eq!(
            f(Rollout::Current, Some(node("a", false, None)), o),
            Rollout::Current,
            "one that does not replace itself is replaced by hand"
        );
        assert_eq!(
            f(Rollout::Current, None, o),
            Rollout::Current,
            "says nothing"
        );
        assert_eq!(
            f(Rollout::Current, Some(node("a", true, None)), None),
            Rollout::Current
        );
        let Rollout::Failed(why) = f(Rollout::Updating, Some(node("a", true, Some(&b))), o) else {
            panic!("not failed")
        };
        assert!(
            why.contains("did not take the core's") && why.contains("2 times"),
            "{why}"
        );
        assert_eq!(
            f(Rollout::Current, Some(node("a", true, Some("c"))), o),
            Rollout::Updating,
            "another binary failed before: this one is tried"
        );
        assert_eq!(
            f(Rollout::Offline, Some(node("a", true, Some(&b))), o),
            Rollout::Offline
        );
    }
}
