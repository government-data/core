//! The lake's one disk under DRBD (core decision 0109): the core gives each
//! lake machine its DRBD node id, tells every node the resource every
//! minute (with the master's tiebreaker once two disks are in the lake),
//! keeps what each node's agent says of itself, and lets a person set the
//! lake's floating address, switch the lake to another machine (evict its
//! primary) or take any of its machines out of it, the first included. Each
//! change a person makes is audited as `lake:drbd:<what>` on `lake/drbd` or
//! `machine/<name>`; a promotion a person forced on a lake machine with the
//! master away (`qd-node lake promote`) is audited once its report says so.
//!
//! A report older than [`auth_gateway::DRBD_REPORT_FRESH`] (its agent reports every
//! minute) is shown with its time as unknown and is never the ground of a
//! change: a lost machine's last word ("Primary, connected") is not taken
//! for what it is now.

use std::sync::Arc;

use auth_gateway::{
    drbd_layout, drbd_spec, is_lake_node, next_node_id, reported_role, reported_up, DrbdLayout,
    DrbdNode, DrbdNodeState, DrbdSpec, LakeDrbdStore, Machine, MachineRole,
};
use domain::{AdminId, AuditEventType, NewActionAudit, RepositoryError};

use super::{main_lake_machine, MachinesError, MachinesService, Origin};

/// One node as Settings → Lake shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct LakeDrbdNodeView {
    pub machine: String,
    pub role: MachineRole,
    pub node_id: u8,
    pub state: DrbdNodeState,
    pub evict: bool,
    /// Its agent's last `qd-lake-drbd status`, and when.
    pub report: Option<serde_json::Value>,
    pub reported_at: Option<std::time::SystemTime>,
    /// The report is older than [`auth_gateway::DRBD_REPORT_FRESH`]: what it says is what
    /// the machine was, not what it is.
    pub stale: bool,
    /// Its part in an update's rollback point, if any.
    pub rollback: Option<auth_gateway::DrbdRollback>,
}

/// The lake's DRBD as Settings → Lake shows it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LakeDrbdView {
    pub address: Option<String>,
    pub nodes: Vec<LakeDrbdNodeView>,
    /// The master's tiebreaker is in the layout (two disks).
    pub tiebreaker: bool,
}

/// Why a change to the lake's DRBD was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LakeDrbdError {
    /// No such lake node.
    NotFound,
    /// Not now: `address` (not an IPv4 address with its prefix),
    /// `not_primary`, `no_peer_in_sync` (no other node is UpToDate),
    /// `no_peer_holds` (a machine silent too long is taken out only while
    /// another one holds the lake, up to date), `primary` (it holds the
    /// lake: switch first), `not_active`.
    NotAllowed(&'static str),
    /// No store here.
    Unavailable,
    Backend(String),
}

impl From<RepositoryError> for LakeDrbdError {
    fn from(e: RepositoryError) -> Self {
        Self::Backend(e.to_string())
    }
}

/// The master as the lake's nodes reach it: its machine name and address.
pub type Master<'a> = Option<(&'a str, &'a str)>;

/// Whether `address` is an IPv4 address with a prefix (`10.0.0.50/24`).
pub fn is_floating_address(address: &str) -> bool {
    let Some((ip, prefix)) = address.split_once('/') else {
        return false;
    };
    let prefix_ok = prefix.parse::<u8>().is_ok_and(|p| (8..=32).contains(&p));
    prefix_ok && ip.parse::<std::net::Ipv4Addr>().is_ok()
}

/// The disk state a node's report says (`UpToDate`, `Inconsistent`, …).
pub fn reported_disk_state(report: &serde_json::Value) -> Option<String> {
    let resource = report.get("drbd")?.as_array()?.first()?;
    let device = resource.get("devices")?.as_array()?.first()?;
    device.get("disk-state")?.as_str().map(str::to_string)
}

/// How far a machine's copy has come while it is the one being written
/// (DRBD's SyncTarget towards the peer holding the lake): its own peer
/// device's `percent-in-sync` for that peer, the lowest of them. The source
/// of a sync (the machine holding the lake, up to date) has none: its copy
/// is whole, and its own count of what the peer still lacks is read at
/// another minute than the peer's, so the two would differ.
pub fn reported_sync_percent(report: &serde_json::Value) -> Option<f64> {
    report
        .get("drbd")?
        .as_array()?
        .first()?
        .get("connections")?
        .as_array()?
        .iter()
        .filter_map(|c| c.get("peer_devices")?.as_array()?.first())
        .filter(|p| {
            p.get("replication-state")
                .and_then(|s| s.as_str())
                .is_some_and(is_sync_target)
        })
        .filter_map(|p| p.get("percent-in-sync")?.as_f64())
        .reduce(f64::min)
}

/// DRBD 9's replication states of the side that receives a sync.
pub(super) fn is_sync_target(state: &str) -> bool {
    matches!(
        state,
        "SyncTarget" | "PausedSyncT" | "StartingSyncT" | "WFBitMapT" | "WFSyncUUID"
    )
}

impl MachinesService {
    /// With the store of the lake's DRBD nodes.
    pub fn with_lake_drbd(mut self, store: Arc<dyn LakeDrbdStore>) -> Self {
        self.lake_drbd = Some(store);
        self
    }

    fn drbd_store(&self) -> Result<&Arc<dyn LakeDrbdStore>, LakeDrbdError> {
        self.lake_drbd.as_ref().ok_or(LakeDrbdError::Unavailable)
    }

    /// The kept nodes; none without the store.
    pub async fn lake_drbd_nodes(&self) -> Result<Vec<DrbdNode>, RepositoryError> {
        match &self.lake_drbd {
            Some(store) => store.nodes().await,
            None => Ok(Vec::new()),
        }
    }

    /// The resource every node writes now.
    pub async fn lake_drbd_layout(
        &self,
        all: &[Machine],
        master: Master<'_>,
    ) -> Result<DrbdLayout, RepositoryError> {
        let nodes = self.lake_drbd_nodes().await?;
        Ok(drbd_layout(all, &nodes, master))
    }

    /// What the lake machine `machine` is told: none when it is not a node
    /// (it runs no DRBD, or left).
    pub async fn lake_drbd_spec(
        &self,
        machine: &Machine,
        all: &[Machine],
        master: Master<'_>,
    ) -> Result<Option<DrbdSpec>, RepositoryError> {
        let Some(store) = &self.lake_drbd else {
            return Ok(None);
        };
        let nodes = believed(store.nodes().await?, self.clock.now());
        let layout = drbd_layout(all, &nodes, master);
        let address = store.address().await?;
        Ok(drbd_spec(&machine.id, &nodes, &layout, address.as_deref()))
    }

    /// Keep what a lake machine's agent says of its DRBD (`qd-lake-drbd
    /// status`). A lake machine that runs DRBD and has no node yet gets its
    /// node id here; a planned switch is done once it is no longer primary;
    /// a leaving node has left once its resource is down.
    pub async fn report_lake_drbd(
        &self,
        machine: &Machine,
        report: &serde_json::Value,
    ) -> Result<(), RepositoryError> {
        let Some(store) = &self.lake_drbd else {
            return Ok(());
        };
        if !is_lake_node(machine) {
            return Ok(());
        }
        let mut nodes = store.nodes().await?;
        if !nodes.iter().any(|n| n.machine_id == machine.id) {
            // Two lake machines at once may race for an id: the loser asks
            // again next minute.
            let taken: Vec<u8> = nodes.iter().map(|n| n.node_id).collect();
            let Some(id) = next_node_id(machine, &taken) else {
                tracing::warn!(machine = %machine.name, "the lake has no DRBD node id left");
                return Ok(());
            };
            if store.assign(&machine.id, id).await? {
                tracing::info!(machine = %machine.name, node_id = id, "a lake machine is a DRBD node");
            }
            nodes = store.nodes().await?;
        }
        let Some(own) = nodes.iter().find(|n| n.machine_id == machine.id) else {
            return Ok(());
        };
        store.report(&machine.id, report, self.clock.now()).await?;
        if let Some(promoted) = new_manual_promotion(own.report.as_ref(), report) {
            self.audit_manual_promotion(machine, promoted).await;
        }
        if own.evict && reported_role(report) != Some("Primary") {
            store.set_evict(&machine.id, false).await?;
            tracing::info!(machine = %machine.name, "the lake left this machine (planned switch)");
        }
        if own.state == DrbdNodeState::Leaving && !reported_up(report) {
            store.set_state(&machine.id, DrbdNodeState::Left).await?;
            tracing::info!(machine = %machine.name, "a lake replica left the lake");
        }
        self.follow_lake_rollback(own, report).await
    }

    /// The lake's DRBD for Settings → Lake.
    pub async fn lake_drbd_view(&self, all: &[Machine]) -> Result<LakeDrbdView, LakeDrbdError> {
        let store = self.drbd_store()?;
        let nodes = store.nodes().await?;
        let address = store.address().await?;
        // The master's address does not change whether it is shown.
        let layout = drbd_layout(all, &nodes, Some(("master", "0.0.0.0")));
        let now = self.clock.now();
        let views = nodes
            .into_iter()
            .filter_map(|n| {
                let m = all.iter().find(|m| m.id == n.machine_id)?;
                let stale = n.stale(now);
                Some(LakeDrbdNodeView {
                    stale,
                    machine: m.name.clone(),
                    role: m.role,
                    node_id: n.node_id,
                    state: n.state,
                    evict: n.evict,
                    report: n.report,
                    reported_at: n.reported_at,
                    rollback: n.rollback,
                })
            })
            .collect();
        Ok(LakeDrbdView {
            address,
            nodes: views,
            tiebreaker: layout.tiebreaker(),
        })
    }

    /// Where the lake is now, for its stable name: its floating address when
    /// set, else the machine whose node says it is primary, else the main
    /// lake machine. `None` while the main lake machine runs no DRBD (the
    /// lake is then reached by that machine's own name, as before).
    pub async fn lake_drbd_address(
        &self,
        all: &[Machine],
    ) -> Result<Option<String>, RepositoryError> {
        let Some(store) = &self.lake_drbd else {
            return Ok(None);
        };
        let nodes = store.nodes().await?;
        let Some(main) = main_lake_machine(all) else {
            return Ok(None);
        };
        let main_runs_drbd = nodes
            .iter()
            .any(|n| n.machine_id == main.id && n.report.as_ref().is_some_and(reported_up));
        if !main_runs_drbd {
            return Ok(None);
        }
        if let Some(address) = store.address().await? {
            let ip = address.split('/').next().unwrap_or_default().to_string();
            return Ok(Some(ip));
        }
        // The node that says now it is primary; with none (every report
        // old, as right after the core itself was down), the one that said
        // so last; else the main lake machine.
        let now = self.clock.now();
        let live = nodes.iter().filter(|n| n.state != DrbdNodeState::Left);
        let fresh = live
            .clone()
            .find(|n| n.fresh_report(now).and_then(reported_role) == Some("Primary"));
        let last = || {
            live.clone()
                .filter(|n| n.report.as_ref().and_then(reported_role) == Some("Primary"))
                .max_by_key(|n| n.reported_at)
        };
        let primary = fresh
            .or_else(last)
            .and_then(|n| all.iter().find(|m| m.id == n.machine_id));
        Ok(primary.unwrap_or(main).address.clone())
    }

    /// Set or clear the lake's floating address.
    pub async fn set_lake_address(
        &self,
        address: Option<&str>,
        by: &AdminId,
        origin: &Origin,
    ) -> Result<(), LakeDrbdError> {
        let store = self.drbd_store()?;
        let address = address.map(str::trim).filter(|a| !a.is_empty());
        if address.is_some_and(|a| !is_floating_address(a)) {
            return Err(LakeDrbdError::NotAllowed("address"));
        }
        store.set_address(address).await?;
        let what = if address.is_some() {
            "address"
        } else {
            "address-cleared"
        };
        self.audit_drbd(what, "lake/drbd".into(), by, origin).await
    }

    /// Switch the lake away from `name`, its primary: its promoter steps
    /// down and another node in sync takes the lake.
    pub async fn evict_lake_node(
        &self,
        name: &str,
        all: &[Machine],
        by: &AdminId,
        origin: &Origin,
    ) -> Result<(), LakeDrbdError> {
        let store = self.drbd_store()?;
        let nodes = believed(store.nodes().await?, self.clock.now());
        let (machine, own) = find_node(name, all, &nodes)?;
        if own.state != DrbdNodeState::Active {
            return Err(LakeDrbdError::NotAllowed("not_active"));
        }
        if own.report.as_ref().and_then(reported_role) != Some("Primary") {
            return Err(LakeDrbdError::NotAllowed("not_primary"));
        }
        if !another_in_sync(&nodes, &machine.id) {
            return Err(LakeDrbdError::NotAllowed("no_peer_in_sync"));
        }
        store.set_evict(&machine.id, true).await?;
        self.audit_drbd("evict", format!("machine/{name}"), by, origin)
            .await
    }

    /// Take the lake machine `name` out of the lake, the first one or a
    /// replica: it leaves (its disk wiped), the others drop it, and it may
    /// then be retired. A machine that reports is taken out only as a
    /// secondary while another node is up to date. One silent for longer
    /// than [`auth_gateway::DRBD_REPORT_FRESH`] (lost, or cut off) only while another
    /// node, reporting, holds the lake (primary) up to date: never on its
    /// last word, so that the data always keeps an up-to-date copy and a
    /// machine that may still hold the lake is not dropped. Audited
    /// `lake:drbd:node-removed`, or `lake:drbd:node-removed-silent` for a
    /// silent one.
    pub async fn remove_lake_node(
        &self,
        name: &str,
        all: &[Machine],
        by: &AdminId,
        origin: &Origin,
    ) -> Result<(), LakeDrbdError> {
        let store = self.drbd_store()?;
        let nodes = believed(store.nodes().await?, self.clock.now());
        let (machine, own) = find_node(name, all, &nodes)?;
        if own.state != DrbdNodeState::Active {
            return Err(LakeDrbdError::NotAllowed("not_active"));
        }
        let what = match &own.report {
            Some(report) => {
                if reported_role(report) == Some("Primary") {
                    return Err(LakeDrbdError::NotAllowed("primary"));
                }
                if !another_in_sync(&nodes, &machine.id) {
                    return Err(LakeDrbdError::NotAllowed("no_peer_in_sync"));
                }
                "node-removed"
            }
            None => {
                if !another_holds(&nodes, &machine.id) {
                    return Err(LakeDrbdError::NotAllowed("no_peer_holds"));
                }
                "node-removed-silent"
            }
        };
        store.set_state(&machine.id, DrbdNodeState::Leaving).await?;
        tracing::info!(machine = %machine.name, role = machine.role.as_str(), what, "a lake machine is taken out of the lake");
        self.audit_drbd(what, format!("machine/{name}"), by, origin)
            .await
    }

    /// Whether `machine` is an active DRBD node of the lake: it is removed
    /// from the lake before it is retired (a removed machine that never
    /// says it left, being down, may be retired).
    pub(super) async fn in_lake_drbd(&self, machine: &Machine) -> Result<bool, MachinesError> {
        let nodes = self.lake_drbd_nodes().await?;
        Ok(nodes
            .iter()
            .any(|n| n.machine_id == machine.id && n.state == DrbdNodeState::Active))
    }

    /// Whether the main lake machine runs DRBD (its node said its resource
    /// is up): the lake's replicas are then copies of its disk, never
    /// bucket-replication targets.
    pub(super) async fn lake_runs_drbd(&self) -> Result<bool, RepositoryError> {
        let Some(store) = &self.lake_drbd else {
            return Ok(false);
        };
        let all = self.registry.list().await?;
        let Some(main) = main_lake_machine(&all) else {
            return Ok(false);
        };
        let nodes = store.nodes().await?;
        Ok(nodes
            .iter()
            .any(|n| n.machine_id == main.id && n.report.as_ref().is_some_and(reported_up)))
    }

    /// Whether the replica `machine` is (or is to be) a DRBD peer of the
    /// lake: it has a node, or the main lake runs DRBD. A read failure says
    /// no (the older path), logged.
    pub(super) async fn replica_is_drbd_peer(&self, machine: &Machine) -> bool {
        let has_node = match self.lake_drbd_nodes().await {
            Ok(nodes) => nodes.iter().any(|n| n.machine_id == machine.id),
            Err(e) => {
                tracing::warn!(error = %e, "the lake's DRBD nodes could not be read");
                false
            }
        };
        has_node
            || self.lake_runs_drbd().await.unwrap_or_else(|e| {
                tracing::warn!(error = %e, "whether the lake runs DRBD could not be read");
                false
            })
    }

    /// Forget a retired machine's node.
    pub(super) async fn forget_lake_drbd(&self, machine: &Machine) {
        if let Some(store) = &self.lake_drbd {
            if let Err(e) = store.forget(&machine.id).await {
                tracing::warn!(machine = %machine.name, error = %e, "a retired machine's DRBD node was not forgotten");
            }
        }
    }

    /// A promotion a person forced on `machine` while the core was away
    /// (`qd-node lake promote`), audited once its report says so:
    /// `lake:drbd:manual-promotion[-forced]` on `machine/<name>`, by no one
    /// the core knows (the person was on the machine). Best effort.
    async fn audit_manual_promotion(&self, machine: &Machine, promoted: &serde_json::Value) {
        let forced = promoted.get("forced").and_then(serde_json::Value::as_bool) == Some(true);
        let what = if forced {
            "manual-promotion-forced"
        } else {
            "manual-promotion"
        };
        let at = promoted
            .get("at")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("?");
        tracing::warn!(machine = %machine.name, at, forced, "a person promoted this lake machine by hand while the core was away");
        let event = NewActionAudit {
            event_type: AuditEventType::ResourceChanged,
            admin_id: None,
            service_account: None,
            job_id: None,
            action: format!("lake:drbd:{what}"),
            resource: format!("machine/{}", machine.name),
            ip: machine.address.clone().unwrap_or_default(),
            user_agent: Some(format!("qd-node lake promote at {at}")),
            occurred_at: self.clock.now(),
        };
        if let Err(e) = self.record(event).await {
            tracing::warn!(machine = %machine.name, error = %e, "a manual promotion could not be audited");
        }
    }

    async fn audit_drbd(
        &self,
        what: &str,
        resource: String,
        by: &AdminId,
        origin: &Origin,
    ) -> Result<(), LakeDrbdError> {
        let event = NewActionAudit {
            event_type: AuditEventType::ResourceChanged,
            admin_id: Some(by.clone()),
            service_account: None,
            job_id: None,
            action: format!("lake:drbd:{what}"),
            resource,
            ip: origin.ip.clone(),
            user_agent: origin.user_agent.clone(),
            occurred_at: self.clock.now(),
        };
        self.record(event).await.map_err(LakeDrbdError::from)
    }
}

fn find_node<'a>(
    name: &str,
    all: &'a [Machine],
    nodes: &'a [DrbdNode],
) -> Result<(&'a Machine, &'a DrbdNode), LakeDrbdError> {
    let machine = all
        .iter()
        .find(|m| m.name == name && is_lake_node(m))
        .ok_or(LakeDrbdError::NotFound)?;
    let own = nodes
        .iter()
        .find(|n| n.machine_id == machine.id)
        .ok_or(LakeDrbdError::NotFound)?;
    Ok((machine, own))
}

/// The nodes with every report older than [`auth_gateway::DRBD_REPORT_FRESH`] at `now`
/// dropped: what a decision may rest on.
fn believed(nodes: Vec<DrbdNode>, now: std::time::SystemTime) -> Vec<DrbdNode> {
    nodes
        .into_iter()
        .map(|mut n| {
            if n.fresh_report(now).is_none() {
                n.report = None;
            }
            n
        })
        .collect()
}

/// The manual promotion a report says, when it is not the one the report
/// before said (`manual_promotion: {at, forced}` of `qd-lake-drbd status`).
fn new_manual_promotion<'a>(
    before: Option<&serde_json::Value>,
    now: &'a serde_json::Value,
) -> Option<&'a serde_json::Value> {
    let promoted = now.get("manual_promotion").filter(|p| p.is_object())?;
    let at = |r: &serde_json::Value| {
        r.get("at")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
    };
    let seen = before.and_then(|b| b.get("manual_promotion")).and_then(at);
    (at(promoted).is_some() && at(promoted) != seen).then_some(promoted)
}

/// Whether a node other than `machine` is active, holds the lake (primary)
/// and says its disk is UpToDate (in believed reports).
fn another_holds(nodes: &[DrbdNode], machine: &auth_gateway::MachineId) -> bool {
    nodes.iter().any(|n| {
        &n.machine_id != machine
            && n.state == DrbdNodeState::Active
            && n.rollback.is_none()
            && n.report.as_ref().and_then(reported_role) == Some("Primary")
            && n.report.as_ref().and_then(reported_disk_state).as_deref() == Some("UpToDate")
    })
}

/// Whether a node other than `machine` is active and says its disk is
/// UpToDate.
/// A copy kept apart for an update is none: it is not followed.
fn another_in_sync(nodes: &[DrbdNode], machine: &auth_gateway::MachineId) -> bool {
    nodes.iter().any(|n| {
        &n.machine_id != machine
            && n.state == DrbdNodeState::Active
            && n.rollback.is_none()
            && n.report.as_ref().and_then(reported_disk_state).as_deref() == Some("UpToDate")
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{is_floating_address, reported_disk_state};

    #[test]
    fn a_floating_address_is_ipv4_with_its_prefix() {
        assert!(is_floating_address("10.0.0.50/24"));
        assert!(!is_floating_address("10.0.0.50"));
        assert!(!is_floating_address("10.0.0.500/24"));
        assert!(!is_floating_address("10.0.0.50/40"));
        assert!(!is_floating_address("lake/24"));
    }

    #[test]
    fn the_disk_state_is_read_from_drbds_own_status() {
        let report = json!({ "role": "Primary", "drbd": [
            { "name": "qd-lake", "devices": [ { "volume": 0, "disk-state": "UpToDate" } ] }
        ] });
        assert_eq!(reported_disk_state(&report).as_deref(), Some("UpToDate"));
        assert_eq!(reported_disk_state(&json!({ "drbd": null })), None);
    }
}
