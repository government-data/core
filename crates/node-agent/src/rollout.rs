//! A release reaching the machine within minutes (gap 5 of the update
//! tests, 2026-12-09): every minute the agent asks the core for its role's
//! revision (`GET /internal/machines/role-state`); when it is not the one
//! it runs, it takes the role again at once (the registry's round:
//! files, images, `up --wait`, recreating a module whose files changed),
//! instead of at the round of hours. After each round, and every minute,
//! it reports the revision it brought up and how each module's containers
//! are (`PUT /internal/machines/role-state`), so the update agent on the
//! master knows when every machine runs the new release healthy, or that
//! one does not. A core without the route (404) is followed as before:
//! the round of hours only.

use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::json;

use crate::api::CallError;
use crate::cert::Credentials;
use crate::registry::{pull_role_round, Docker, Pulled, RegistryGate, Round};
use crate::restart::identity;
use crate::role_hosts::Host;
use crate::store::FileStore;

/// How often the revision is asked and the report sent.
pub const LOOK_EVERY: Duration = Duration::from_secs(60);

/// One container as `docker compose ps --all --format json` says it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Container {
    /// The container's name (`lake-rustfs-gate-1`).
    #[serde(rename = "Name", default)]
    pub name: String,
    #[serde(rename = "Service", default)]
    pub service: String,
    #[serde(rename = "State", default)]
    pub state: String,
    #[serde(rename = "Health", default)]
    pub health: String,
    #[serde(rename = "ExitCode", default)]
    pub exit_code: i64,
}

/// The containers of `ps --format json`: one object per line, or one array.
pub fn containers(output: &str) -> Result<Vec<Container>, String> {
    let output = output.trim();
    if output.starts_with('[') {
        return serde_json::from_str(output).map_err(|e| format!("docker compose ps: {e}"));
    }
    output
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).map_err(|e| format!("docker compose ps: {e}")))
        .collect()
}

/// How one module runs here: `healthy`, `starting` or `unhealthy`, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleRun {
    pub name: String,
    pub state: &'static str,
    pub detail: Option<String>,
    /// Unhealthy: its failing containers' last lines ([`failing_lines`]).
    pub logs: Option<String>,
}

/// Whether a container runs well: running and healthy (or without a
/// healthcheck), starting, or a one-shot that ended well.
fn runs_well(c: &Container) -> bool {
    let up = c.health.is_empty() || c.health == "healthy";
    (c.state == "running" && (up || c.health == "starting"))
        || c.state == "created"
        || (c.state == "exited" && c.exit_code == 0)
}

/// The most containers of a module whose lines are read.
const MOST: usize = 2;
/// How many of a container's last lines are read.
pub const TAIL_LINES: usize = 50;
/// The most bytes of one container's lines kept (its last lines).
pub const TAIL_BYTES: usize = 2048;

/// The last lines of `all`'s containers that do not run well (at most
/// two), each masked ([`logging::redact_text`]) and within [`TAIL_BYTES`],
/// under a heading naming it: `Last lines of NAME (state):`. Gap 8 of the
/// update tests: a short-lived container's logs never reached Loki.
pub async fn failing_lines(docker: &dyn Docker, all: &[Container]) -> Option<String> {
    let mut blocks = Vec::new();
    for c in all
        .iter()
        .filter(|c| !runs_well(c) && !c.name.is_empty())
        .take(MOST)
    {
        let state = if c.health.is_empty() {
            c.state.clone()
        } else {
            format!("{}, {}", c.state, c.health)
        };
        let lines = match docker.logs(&c.name).await {
            Ok(out) => logging::last_lines(&logging::redact_text(&out), TAIL_BYTES),
            Err(e) => {
                tracing::debug!(container = %c.name, "its logs: {e}");
                continue;
            }
        };
        if !lines.is_empty() {
            blocks.push(format!("Last lines of {} ({state}):\n{lines}", c.name));
        }
    }
    (!blocks.is_empty()).then(|| blocks.join("\n\n"))
}

/// A module's state from its `services`' containers: unhealthy when one is
/// missing, restarting, exited (but a one that ended well, a one-shot),
/// dead or unhealthy; starting while one starts; else healthy.
pub fn module_run(name: &str, services: &[String], all: &[Container]) -> ModuleRun {
    let mut sick = Vec::new();
    let mut starting = false;
    for s in services {
        let mine: Vec<&Container> = all.iter().filter(|c| &c.service == s).collect();
        if mine.is_empty() {
            sick.push(format!("{s} has no container"));
        }
        for c in mine {
            let up = c.health.is_empty() || c.health == "healthy";
            if c.state == "running" && up {
                continue;
            }
            if (c.state == "running" && c.health == "starting") || c.state == "created" {
                starting = true;
                continue;
            }
            if c.state == "exited" && c.exit_code == 0 {
                continue;
            }
            sick.push(if c.health.is_empty() {
                format!("{s} is {}", c.state)
            } else {
                format!("{s} is {}, {}", c.state, c.health)
            });
        }
    }
    let (state, detail) = if !sick.is_empty() {
        ("unhealthy", Some(sick.join("; ")))
    } else if starting {
        ("starting", None)
    } else {
        ("healthy", None)
    };
    ModuleRun {
        name: name.to_string(),
        state,
        detail,
        logs: None,
    }
}

/// What the core says the machine should run: its role's revision and the
/// other live machines (`None` from a core that does not say them).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wanted {
    pub revision: Option<String>,
    pub machines: Option<Vec<Host>>,
    /// The SHA-256 of the qd-node the core offers (`None` from a core that
    /// does not say: it keeps itself).
    pub node: Option<String>,
    /// This machine's part of the lake's DRBD (core decision 0109), on a
    /// lake machine that is one of its nodes.
    pub lake: Option<crate::lake_drbd::Spec>,
    /// The revoked certificates' serials (sdk decision 0034, amendment of
    /// 2026-12-10); `None` from a core that does not say them.
    pub revoked: Option<Vec<String>>,
    /// The machines whose earlier certificates are revoked (third amendment
    /// of 2026-12-10); `None` from a core that does not say them.
    pub revoked_before: Option<Vec<crate::revoked::Before>>,
    /// A renewal a person asked (`qd renew`, [`crate::renew_request`]):
    /// the value to serve once; `None` when none is asked.
    pub renew: Option<String>,
}

/// The core's route, presenting the machine's certificate.
#[async_trait]
pub trait RoleStateGate: Send + Sync {
    /// The revision the machine's role should run (`None`: no installed
    /// module declares it).
    async fn revision(&self, identity: &Credentials, ca: &str)
        -> Result<Option<String>, CallError>;
    /// The revision and the other live machines, as one answer.
    async fn wanted(&self, identity: &Credentials, ca: &str) -> Result<Wanted, CallError> {
        Ok(Wanted {
            revision: self.revision(identity, ca).await?,
            machines: None,
            node: None,
            lake: None,
            revoked: None,
            revoked_before: None,
            renew: None,
        })
    }
    /// The lake's DRBD tool the core serves (`GET
    /// /internal/machines/lake-drbd`).
    async fn lake_tool(&self, _identity: &Credentials, _ca: &str) -> Result<Vec<u8>, CallError> {
        Err(CallError::Rejected(404))
    }
    /// What it runs.
    async fn report(
        &self,
        identity: &Credentials,
        ca: &str,
        body: &serde_json::Value,
    ) -> Result<(), CallError>;
}

/// The report's body; `node`, what the node agent says of itself
/// ([`crate::self_update::NodeSelf::report`]).
pub fn report_body(
    revision: &str,
    modules: &[ModuleRun],
    node: Option<&serde_json::Value>,
) -> serde_json::Value {
    let mut body = json!({
        "revision": revision,
        "modules": modules.iter().map(|m| {
            let mut v = json!({ "name": m.name, "state": m.state });
            if let Some(d) = &m.detail {
                v["detail"] = json!(d);
            }
            if let Some(l) = &m.logs {
                v["logs"] = json!(l);
            }
            v
        }).collect::<Vec<_>>(),
    });
    if let Some(node) = node {
        body["node"] = node.clone();
    }
    body
}

/// What the agent keeps between minutes.
#[derive(Debug, Default)]
pub struct Follower {
    /// The revision last brought up with every module started.
    applied: Option<String>,
    /// The last round: its revision, modules and failure.
    last: Option<Round>,
    /// The last round the core's grant named a revision for: what the
    /// machine runs while later rounds get no grant (a core just restarted
    /// has no registry token until the update agent tells it, 503), so its
    /// report, and the lake's status in it, still reach the core.
    ran: Option<Round>,
    /// When the next round is due anyway (hours after a good one, minutes
    /// after a failed one).
    due_in: Duration,
    /// The core answers the revision (not a 404 of an older core).
    reports: bool,
    /// The qd-node the core offered at its last answer.
    offered_node: Option<String>,
    /// What the report says of the node agent itself.
    pub node: Option<serde_json::Value>,
    /// The lake's disk under DRBD, on a lake machine that joined with it.
    pub lake: Option<crate::lake_drbd::LakeFollower>,
}

impl Follower {
    pub fn new() -> Self {
        Self {
            reports: true,
            lake: crate::lake_drbd::LakeFollower::from_env(),
            ..Self::default()
        }
    }

    /// One minute: ask the revision, take the role when it changed or the
    /// round is due, report. `since` is the time since the last round.
    pub async fn minute(
        &mut self,
        store: &FileStore,
        gate: &dyn Gates,
        docker: &dyn Docker,
        modules: &Path,
        since: Duration,
    ) -> Option<Pulled> {
        let Wanted {
            revision: wanted,
            machines,
            node,
            lake,
            revoked,
            revoked_before,
            renew,
        } = self.wanted(store, gate).await;
        self.offered_node = node;
        // An answer of a core that says the lists (always there in it) says
        // whether a renewal is asked; no answer changes nothing.
        if revoked.is_some() {
            crate::renew_request::keep(store.dir(), renew.as_deref());
        }
        crate::revoked::keep(store.dir(), revoked.as_deref(), revoked_before.as_deref());
        if let Some(follower) = self.lake.as_mut() {
            let tool = crate::lake_drbd::HostTool::default();
            let id = identity(store).ok();
            follower
                .minute(
                    lake.as_ref(),
                    &tool,
                    gate,
                    id.as_ref().map(|(i, ca)| (i, ca.as_str())),
                )
                .await;
        }
        // Against what the last round brought up (or tried to: a round that
        // failed is not tried again before it is due); a round that got no
        // grant says nothing, so against the last one applied. Going back
        // to the revision applied before a failed one is a change too.
        let last = self
            .last
            .as_ref()
            .and_then(|r| r.revision.clone())
            .or_else(|| self.applied.clone());
        let changed = wanted.is_some() && wanted != last;
        // A machine joined or retired: the names the last granted round
        // wrote (`hosts.yml`) are not the core's any more.
        let had = self.last.as_ref().and_then(|r| r.machines.as_deref());
        let moved = wanted.is_some()
            && matches!((machines.as_deref(), had), (Some(now), Some(had)) if !same_hosts(now, had));
        let mut pulled = None;
        if self.last.is_none() || since >= self.due_in || changed || moved {
            if changed {
                tracing::info!("the role's revision changed: taking it now");
            } else if moved {
                tracing::info!("the other machines changed: taking the role again for their names");
            }
            let started = std::time::Instant::now();
            let round = pull_role_round(store, gate, docker).await;
            say_round(&round, started);
            self.due_in = round.pulled.next_in();
            if matches!(round.pulled, Pulled::All(_)) {
                self.applied = round.revision.clone();
            }
            pulled = Some(round.pulled.clone());
            if round.revision.is_some() {
                self.ran = Some(round.clone());
            }
            self.last = Some(round);
        }
        // Every minute: the other machines' names in the running
        // containers, in place (none recreated).
        if let Some(round) = &self.last {
            if let Some(machines) = &round.machines {
                crate::role_hosts::sync_live(
                    docker,
                    modules,
                    &round.modules,
                    machines,
                    &round.hosts_before,
                )
                .await;
            }
        }
        if self.reports {
            self.report(store, gate, docker, modules).await;
        }
        pulled
    }

    /// The SHA-256 of the qd-node the core offered at its last answer.
    pub fn offered_node(&self) -> Option<&str> {
        self.offered_node.as_deref()
    }

    async fn wanted(&mut self, store: &FileStore, gate: &dyn Gates) -> Wanted {
        let Ok((identity, ca)) = identity(store) else {
            return Wanted::default();
        };
        match gate.wanted(&identity, &ca).await {
            Ok(w) => {
                self.reports = true;
                w
            }
            Err(CallError::Rejected(404)) => {
                if self.reports {
                    tracing::info!("the core does not say its revision: the round of hours only");
                }
                self.reports = false;
                Wanted::default()
            }
            Err(e) => {
                tracing::debug!("the role's revision, again in a minute: {e}");
                Wanted::default()
            }
        }
    }

    /// What it runs: the last round's revision and each module's state;
    /// a round that failed before starting anything says so as starting.
    async fn report(&self, store: &FileStore, gate: &dyn Gates, docker: &dyn Docker, root: &Path) {
        let granted = self.last.as_ref().filter(|r| r.revision.is_some());
        let Some(round) = granted.or(self.ran.as_ref()) else {
            return;
        };
        let Some(revision) = &round.revision else {
            return;
        };
        let mut runs = Vec::new();
        for (name, services) in &round.modules {
            let dir: PathBuf = root.join(name);
            let run = match docker.states(name, &dir, services).await {
                Ok(all) => {
                    let mut run = module_run(name, services, &all);
                    if run.state == "unhealthy" {
                        run.logs = failing_lines(docker, &all).await;
                    }
                    run
                }
                Err(e) => ModuleRun {
                    name: name.clone(),
                    state: "unhealthy",
                    detail: Some(e),
                    logs: None,
                },
            };
            runs.push(run);
        }
        if let Pulled::Retry(why) = &round.pulled {
            if round.failed.is_none() {
                // Nothing was started (a pull, the files): it is retried.
                for r in &mut runs {
                    r.state = "starting";
                    r.detail = Some(format!("retrying: {why}"));
                }
            } else if let Some((module, err)) = &round.failed {
                for r in runs.iter_mut().filter(|r| &r.name == module) {
                    if r.state == "healthy" {
                        r.state = "unhealthy";
                        r.detail = Some(crate::registry::headline(err).to_string());
                    }
                    // What Compose said, last: the core keeps a report's
                    // logs' end.
                    if let Some(said) = crate::registry::docker_said(err) {
                        let compose =
                            format!("Docker said ({}):\n{said}", crate::registry::headline(err));
                        r.logs = Some(match r.logs.take() {
                            Some(lines) => format!("{lines}\n\n{compose}"),
                            None => compose,
                        });
                    }
                }
            }
        }
        let Ok((identity, ca)) = identity(store) else {
            return;
        };
        let mut body = report_body(revision, &runs, self.node.as_ref());
        if let Some(status) = self.lake.as_ref().and_then(|l| l.status.as_ref()) {
            body["lake"] = status.clone();
        }
        // The machine's clock as it is sent: the core compares it with its
        // own when it arrives.
        let synchronized = crate::clock::synchronized().await;
        body["clock"] = crate::clock::report(std::time::SystemTime::now(), synchronized);
        if let Err(e) = gate.report(&identity, &ca, &body).await {
            tracing::debug!("what the machine runs, told again in a minute: {e}");
        }
    }
}

/// The route's answer, `{"revision": "<hex>" | null, "machines"?: [...]}`;
/// `None` when it is not one.
pub fn wanted_from(body: &[u8]) -> Option<Wanted> {
    #[derive(Deserialize)]
    struct Answer {
        revision: Option<String>,
        #[serde(default)]
        machines: Option<Vec<Host>>,
        #[serde(default)]
        node: Option<Node>,
        #[serde(default)]
        lake: Option<serde_json::Value>,
        #[serde(default)]
        revoked: Option<Vec<String>>,
        #[serde(default)]
        revoked_before: Option<Vec<crate::revoked::Before>>,
        #[serde(default)]
        renew: Option<String>,
    }
    #[derive(Deserialize)]
    struct Node {
        sha256: String,
    }
    let a: Answer = serde_json::from_slice(body).ok()?;
    let node = a
        .node
        .map(|n| n.sha256.to_ascii_lowercase())
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()));
    Some(Wanted {
        revision: a.revision,
        machines: a.machines,
        node,
        lake: a.lake.and_then(|v| serde_json::from_value(v).ok()),
        revoked: a.revoked.map(|r| crate::revoked::normal(&r)),
        revoked_before: a.revoked_before.map(|r| crate::revoked::normal_before(&r)),
        renew: a.renew,
    })
}

/// The same machines with the same names, in any order.
fn same_hosts(a: &[Host], b: &[Host]) -> bool {
    let key = |hosts: &[Host]| {
        let mut k: Vec<(String, Vec<String>)> = hosts
            .iter()
            .map(|h| {
                let mut names = h.names.clone();
                names.sort();
                (h.address.clone(), names)
            })
            .collect();
        k.sort();
        k
    };
    key(a) == key(b)
}

/// The round's line: done (INFO) or why not (WARN), with its revision,
/// modules and how long it took.
fn say_round(round: &Round, started: std::time::Instant) {
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let revision: String = round
        .revision
        .as_deref()
        .unwrap_or_default()
        .chars()
        .take(12)
        .collect();
    let modules = round
        .modules
        .iter()
        .map(|(m, _)| m.as_str())
        .collect::<Vec<_>>()
        .join(",");
    match &round.pulled {
        Pulled::All(images) => tracing::info!(
            phase = "role_round", %revision, %modules, images, duration_ms,
            "the role's release runs: images pulled, modules up"
        ),
        Pulled::Retry(why) => tracing::warn!(
            phase = "role_round", %revision, %modules, duration_ms, cause = %why,
            "the role's release did not come up: again later"
        ),
        _ => {}
    }
}

/// The registry and the role's state, as one API.
pub trait Gates: RegistryGate + RoleStateGate {}
impl<T: RegistryGate + RoleStateGate> Gates for T {}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(service: &str, state: &str, health: &str, exit: i64) -> Container {
        Container {
            name: format!("lake-rustfs-{service}-1"),
            service: service.into(),
            state: state.into(),
            health: health.into(),
            exit_code: exit,
        }
    }

    fn host(address: &str, names: &[&str]) -> Host {
        Host {
            names: names.iter().map(|n| (*n).to_string()).collect(),
            address: address.into(),
        }
    }

    #[test]
    fn the_answer_says_a_renewal_asked() {
        let w = wanted_from(br#"{"revision":null,"revoked":[],"renew":"1765440000"}"#).unwrap();
        assert_eq!(w.renew.as_deref(), Some("1765440000"));
        assert_eq!(wanted_from(br#"{"revision":null}"#).unwrap().renew, None);
    }

    #[test]
    fn the_answer_says_the_revision_and_the_machines_when_the_core_does() {
        let w = wanted_from(
            br#"{"revision":"r1","machines":[{"names":["trino-worker-2"],"address":"10.0.0.2"}]}"#,
        )
        .unwrap();
        assert_eq!(w.revision.as_deref(), Some("r1"));
        assert_eq!(
            w.machines,
            Some(vec![host("10.0.0.2", &["trino-worker-2"])])
        );
        let old = wanted_from(br#"{"revision":null}"#).unwrap();
        assert_eq!(old, Wanted::default(), "an older core: no machines");
        let sha = "A".repeat(64);
        let w =
            wanted_from(format!(r#"{{"revision":"r","node":{{"sha256":"{sha}"}}}}"#).as_bytes())
                .unwrap();
        assert_eq!(w.node, Some("a".repeat(64)), "the qd-node the core offers");
        let w = wanted_from(br#"{"revision":"r","node":{"sha256":"nope"}}"#).unwrap();
        assert_eq!(w.node, None, "not a SHA-256: nothing taken");
        assert!(wanted_from(b"not json").is_none());
    }

    #[test]
    fn the_same_machines_in_another_order_are_the_same() {
        let a = [host("10.0.0.2", &["w2", "x.w2"]), host("10.0.0.3", &["w3"])];
        let b = [host("10.0.0.3", &["w3"]), host("10.0.0.2", &["x.w2", "w2"])];
        assert!(same_hosts(&a, &b));
        assert!(!same_hosts(&a, &b[..1]), "one retired");
        assert!(
            !same_hosts(
                &a,
                &[host("10.0.0.9", &["w2", "x.w2"]), host("10.0.0.3", &["w3"])]
            ),
            "moved"
        );
    }

    #[test]
    fn a_module_is_healthy_starting_or_unhealthy_by_its_containers() {
        let services = vec!["rustfs".to_string(), "gate".to_string()];
        let run = |all: &[Container]| module_run("lake-rustfs", &services, all);
        let ok = [
            c("rustfs", "running", "healthy", 0),
            c("gate", "running", "", 0),
        ];
        assert_eq!(run(&ok).state, "healthy");
        let starting = [
            c("rustfs", "running", "starting", 0),
            c("gate", "running", "", 0),
        ];
        assert_eq!(run(&starting).state, "starting");
        let looping = [
            c("rustfs", "restarting", "", 1),
            c("gate", "running", "", 0),
        ];
        let r = run(&looping);
        assert_eq!(
            (r.state, r.detail.as_deref()),
            ("unhealthy", Some("rustfs is restarting"))
        );
        let sick = [c("rustfs", "running", "unhealthy", 0)];
        let r = run(&sick);
        assert_eq!(r.state, "unhealthy");
        assert_eq!(
            r.detail.as_deref(),
            Some("rustfs is running, unhealthy; gate has no container")
        );
        let oneshot = [c("rustfs", "running", "", 0), c("gate", "exited", "", 0)];
        assert_eq!(run(&oneshot).state, "healthy", "a one-shot that ended well");
        assert_eq!(containers("").unwrap(), []);
        assert_eq!(
            containers(
                r#"[{"Name":"lake-rustfs-gate-1","Service":"gate","State":"running","Health":""}]"#
            )
            .unwrap(),
            [c("gate", "running", "", 0)]
        );
    }

    #[test]
    fn the_report_names_the_revision_and_each_module() {
        let body = report_body(
            "ab",
            &[ModuleRun {
                name: "lake-rustfs".into(),
                state: "unhealthy",
                detail: Some("gate is restarting".into()),
                logs: Some("Last lines of lake-rustfs-gate-1 (restarting):\nboom".into()),
            }],
            Some(&json!({"version": "0.1.0", "sha256": "ab", "self_update": true})),
        );
        assert_eq!(
            body,
            json!({"revision": "ab", "modules": [
                {"name": "lake-rustfs", "state": "unhealthy", "detail": "gate is restarting",
                 "logs": "Last lines of lake-rustfs-gate-1 (restarting):\nboom"}
            ], "node": {"version": "0.1.0", "sha256": "ab", "self_update": true}})
        );
    }
}
