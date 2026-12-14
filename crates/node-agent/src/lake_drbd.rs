//! The lake's one disk under DRBD (core decision 0109), on a lake machine
//! that joined with it (`QD_LAKE_DRBD_DISK`, written by qd-join): every
//! minute the agent applies what the core says of the lake (the role
//! state's `lake`: the resource's nodes, this machine's node, the lake's
//! floating address, whether it leaves or steps down) with the host's tool
//! `qd-lake-drbd`, which it keeps the core's (its SHA-256 in the answer),
//! and reports the tool's `status` in its role-state report. The tool does
//! the work as root (DRBD, drbd-reactor's promoter, the mount, the
//! address); nothing here writes on the disk itself.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde::Deserialize;

use crate::cert::Credentials;
use crate::rollout::RoleStateGate;

/// Where qd-join puts the tool.
pub const TOOL: &str = "/usr/local/sbin/qd-lake-drbd";

/// One node of the resource, as the core says it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SpecNode {
    pub name: String,
    pub node_id: u8,
    pub address: String,
    #[serde(default)]
    pub diskless: bool,
}

/// The tool the core serves.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SpecTool {
    pub sha256: String,
}

/// What the core says this machine's part of the lake is.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Spec {
    /// This machine's name.
    #[serde(rename = "self")]
    pub me: String,
    pub nodes: Vec<SpecNode>,
    #[serde(default)]
    pub first: bool,
    #[serde(default)]
    pub leaving: bool,
    #[serde(default)]
    pub evict: bool,
    #[serde(default)]
    pub address: Option<String>,
    #[serde(default)]
    pub grow_to: Option<u64>,
    /// Its part in an update's rollback point (2026-12-13): `aside` and
    /// `apart` (kept apart), `take`, `step_down`, `rejoin`; and the node id
    /// of the other side.
    #[serde(default)]
    pub rollback: Option<String>,
    #[serde(default)]
    pub rollback_peer: Option<u8>,
    #[serde(default)]
    pub tool: Option<SpecTool>,
}

/// Whether `s` can stand in one field of the tool's `NAME:ID:ADDRESS`.
fn field(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 253
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
}

/// The tool's `apply` arguments for `spec` on the disk `disk` (`None` on
/// the master's tiebreaker); `None` when the spec has a value out of form.
pub fn apply_args(spec: &Spec, disk: Option<&str>) -> Option<Vec<String>> {
    if !field(&spec.me) {
        return None;
    }
    let mut args = vec![
        "apply".to_string(),
        "--self".into(),
        spec.me.clone(),
        "--disk".into(),
        disk.unwrap_or("none").to_string(),
    ];
    if spec.leaving {
        args.push("--leaving".into());
        return Some(args);
    }
    for n in &spec.nodes {
        if !field(&n.name) || !field(&n.address) || n.node_id > 31 {
            return None;
        }
        let kind = if n.diskless { ":diskless" } else { "" };
        args.push("--node".into());
        args.push(format!("{}:{}:{}{kind}", n.name, n.node_id, n.address));
    }
    if spec.first {
        args.push("--first".into());
    }
    if let Some(address) = &spec.address {
        let ok = address.split_once('/').is_some_and(|(ip, p)| {
            ip.parse::<std::net::Ipv4Addr>().is_ok() && p.parse::<u8>().is_ok()
        });
        if !ok {
            return None;
        }
        args.push("--address".into());
        args.push(address.clone());
    }
    if let Some(bytes) = spec.grow_to {
        args.push("--grow-to".into());
        args.push(bytes.to_string());
    }
    if let Some(part) = &spec.rollback {
        let part = match part.as_str() {
            "aside" | "apart" => "aside",
            "take" => "take",
            "step_down" => "step-down",
            "rejoin" => "rejoin",
            _ => return None,
        };
        args.push("--rollback".into());
        args.push(part.into());
        if let Some(peer) = spec.rollback_peer {
            if peer > 31 {
                return None;
            }
            args.push("--rollback-peer".into());
            args.push(peer.to_string());
        }
    }
    Some(args)
}

/// The spec in the role state's answer, if any.
pub fn spec_from(answer: &serde_json::Value) -> Option<Spec> {
    serde_json::from_value(answer.get("lake")?.clone()).ok()
}

/// The host's tool.
#[async_trait]
pub trait LakeTool: Send + Sync {
    /// Run it with `args`; its standard output, or why it failed.
    async fn run(&self, args: &[String]) -> Result<String, String>;
    /// The SHA-256 of the tool in place, if there is one.
    fn sha256(&self) -> Option<String>;
    /// Put `bytes` in the tool's place.
    fn put(&self, bytes: &[u8]) -> Result<(), String>;
}

/// The tool at [`TOOL`].
#[derive(Debug, Clone)]
pub struct HostTool {
    pub path: PathBuf,
}

impl Default for HostTool {
    fn default() -> Self {
        Self {
            path: PathBuf::from(TOOL),
        }
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[async_trait]
impl LakeTool for HostTool {
    async fn run(&self, args: &[String]) -> Result<String, String> {
        let out = tokio::process::Command::new(&self.path)
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .await
            .map_err(|e| format!("{}: {e}", self.path.display()))?;
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if out.status.success() {
            if !stderr.is_empty() {
                tracing::info!(component = "lake-drbd", "{stderr}");
            }
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(if stderr.is_empty() {
                format!("exit {}", out.status)
            } else {
                stderr
            })
        }
    }

    fn sha256(&self) -> Option<String> {
        std::fs::read(&self.path).ok().map(|b| sha256_hex(&b))
    }

    fn put(&self, bytes: &[u8]) -> Result<(), String> {
        use std::os::unix::fs::PermissionsExt;
        let next = self.path.with_extension("new");
        std::fs::write(&next, bytes).map_err(|e| format!("{}: {e}", next.display()))?;
        std::fs::set_permissions(&next, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("{}: {e}", next.display()))?;
        std::fs::rename(&next, &self.path).map_err(|e| format!("{}: {e}", self.path.display()))
    }
}

/// What the agent keeps of the lake between minutes.
#[derive(Debug, Default)]
pub struct LakeFollower {
    /// The disk qd-join named.
    disk: Option<String>,
    /// The last arguments applied and how that went, so a minute that
    /// changes nothing logs nothing.
    last: Option<(Vec<String>, Result<(), String>)>,
    /// The last status, for the report.
    pub status: Option<serde_json::Value>,
    /// Where the role backups go (`QD_BACKUP_DIR`, else the agent's
    /// `backups`): the report carries that file system's size and free
    /// bytes, which the lake's role backup needs once more than its lake
    /// holds (2026-12-12).
    pub backups: Option<std::path::PathBuf>,
}

impl LakeFollower {
    /// For the disk `QD_LAKE_DRBD_DISK` names, if any.
    pub fn from_env() -> Option<Self> {
        let disk = std::env::var("QD_LAKE_DRBD_DISK").ok()?;
        let disk = disk.trim().to_string();
        (disk.starts_with('/')).then(|| Self {
            disk: Some(disk),
            ..Self::default()
        })
    }

    /// One minute: the tool kept the core's, the spec applied, a planned
    /// switch done, the status read.
    pub async fn minute<G: RoleStateGate + ?Sized>(
        &mut self,
        spec: Option<&Spec>,
        tool: &dyn LakeTool,
        gate: &G,
        identity: Option<(&Credentials, &str)>,
    ) {
        if let (Some(spec), Some((id, ca))) = (spec, identity) {
            if let Some(want) = &spec.tool {
                refresh(tool, gate, id, ca, &want.sha256).await;
            }
        }
        if let Some(spec) = spec {
            match apply_args(spec, self.disk.as_deref()) {
                Some(args) => {
                    let done = tool.run(&args).await.map(|_| ());
                    let same = self.last.as_ref() == Some(&(args.clone(), done.clone()));
                    if !same {
                        match &done {
                            Ok(()) => tracing::info!(
                                component = "lake-drbd",
                                nodes = spec.nodes.len(),
                                leaving = spec.leaving,
                                "the lake's DRBD layout applied"
                            ),
                            Err(e) => {
                                tracing::warn!(component = "lake-drbd", cause = %e, "the lake's DRBD layout was not applied: again in a minute")
                            }
                        }
                    }
                    self.last = Some((args, done));
                }
                None => tracing::warn!(
                    component = "lake-drbd",
                    "the core's lake layout has a value out of form: not applied"
                ),
            }
        }
        self.status = self.read(tool).await;
        let primary = self
            .status
            .as_ref()
            .and_then(|s| s.get("role"))
            .and_then(serde_json::Value::as_str)
            == Some("Primary");
        if spec.is_some_and(|s| s.evict) && primary {
            match tool.run(&["evict".to_string()]).await {
                Ok(_) => {
                    tracing::info!(
                        component = "lake-drbd",
                        "the lake leaves this machine (a planned switch)"
                    );
                    self.status = self.read(tool).await;
                }
                Err(e) => {
                    tracing::warn!(component = "lake-drbd", cause = %e, "the planned switch failed: again in a minute")
                }
            }
        }
    }
}

impl LakeFollower {
    /// The tool's status with the role backups' room in it.
    async fn read(&self, tool: &dyn LakeTool) -> Option<serde_json::Value> {
        let status = read_status(tool).await?;
        let room = self.backups.as_deref().and_then(backup_room);
        Some(with_backup_room(status, room))
    }
}

/// The size and free bytes of the file system where `dir` is (its nearest
/// folder that exists: the first dump makes it).
pub fn backup_room(dir: &std::path::Path) -> Option<(u64, u64)> {
    let at = dir.ancestors().find(|d| d.is_dir())?;
    let s = rustix::fs::statvfs(at).ok()?;
    Some((
        s.f_blocks.saturating_mul(s.f_frsize),
        s.f_bavail.saturating_mul(s.f_frsize),
    ))
}

/// `status` with `backups_bytes` and `backups_free_bytes` (null when not
/// known): what the core shows the update agent, whose doctor and update
/// check that the lake's role backup fits there.
pub fn with_backup_room(
    mut status: serde_json::Value,
    room: Option<(u64, u64)>,
) -> serde_json::Value {
    if let Some(object) = status.as_object_mut() {
        let (size, free) = match room {
            Some((size, free)) => (serde_json::json!(size), serde_json::json!(free)),
            None => (serde_json::Value::Null, serde_json::Value::Null),
        };
        object.insert("backups_bytes".into(), size);
        object.insert("backups_free_bytes".into(), free);
    }
    status
}

async fn read_status(tool: &dyn LakeTool) -> Option<serde_json::Value> {
    match tool.run(&["status".to_string()]).await {
        Ok(out) => serde_json::from_str(out.trim()).ok(),
        Err(e) => {
            tracing::debug!(component = "lake-drbd", "its status: {e}");
            None
        }
    }
}

/// The tool replaced with the core's when its SHA-256 is not `want`.
async fn refresh<G: RoleStateGate + ?Sized>(
    tool: &dyn LakeTool,
    gate: &G,
    id: &Credentials,
    ca: &str,
    want: &str,
) {
    let want = want.to_ascii_lowercase();
    if want.len() != 64 || tool.sha256().as_deref() == Some(want.as_str()) {
        return;
    }
    match gate.lake_tool(id, ca).await {
        Ok(bytes) if sha256_hex(&bytes) == want => match tool.put(&bytes) {
            Ok(()) => {
                tracing::info!(component = "lake-drbd", sha256 = %want, "the lake's DRBD tool replaced with the core's")
            }
            Err(e) => {
                tracing::warn!(component = "lake-drbd", cause = %e, "the lake's DRBD tool could not be replaced")
            }
        },
        Ok(_) => tracing::warn!(
            component = "lake-drbd",
            "the core's lake DRBD tool is not the one it names: kept the one in place"
        ),
        Err(e) => tracing::debug!(
            component = "lake-drbd",
            "the core's lake DRBD tool, again in a minute: {e}"
        ),
    }
}

/// The tool's path under `root` (tests).
pub fn tool_in(root: &Path) -> HostTool {
    HostTool {
        path: root.join("qd-lake-drbd"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec(v: serde_json::Value) -> Spec {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn the_spec_becomes_the_tools_arguments() {
        let s = spec(json!({
            "self": "lake-2",
            "nodes": [
                {"name": "lake-1", "node_id": 0, "address": "10.0.0.11"},
                {"name": "lake-2", "node_id": 1, "address": "10.0.0.12"},
                {"name": "qd-master", "node_id": 31, "address": "10.0.0.10", "diskless": true}
            ],
            "address": "10.0.0.50/24",
            "grow_to": 1024
        }));
        assert_eq!(
            apply_args(&s, Some("/dev/vdb")).unwrap(),
            [
                "apply",
                "--self",
                "lake-2",
                "--disk",
                "/dev/vdb",
                "--node",
                "lake-1:0:10.0.0.11",
                "--node",
                "lake-2:1:10.0.0.12",
                "--node",
                "qd-master:31:10.0.0.10:diskless",
                "--address",
                "10.0.0.50/24",
                "--grow-to",
                "1024"
            ]
        );
        let first = spec(json!({"self": "lake-1", "first": true,
            "nodes": [{"name": "lake-1", "node_id": 0, "address": "10.0.0.11"}]}));
        assert!(apply_args(&first, Some("/dev/vdb"))
            .unwrap()
            .contains(&"--first".to_string()));
        let leaving = spec(json!({"self": "lake-2", "leaving": true, "nodes": []}));
        assert_eq!(
            apply_args(&leaving, Some("/dev/vdb")).unwrap(),
            [
                "apply",
                "--self",
                "lake-2",
                "--disk",
                "/dev/vdb",
                "--leaving"
            ]
        );
        let tiebreaker = spec(json!({"self": "m", "nodes": []}));
        assert_eq!(apply_args(&tiebreaker, None).unwrap()[4], "none");
        let apart = spec(json!({"self": "l", "nodes": [], "rollback": "apart"}));
        assert!(apply_args(&apart, Some("/dev/vdb"))
            .unwrap()
            .ends_with(&["--rollback".to_string(), "aside".to_string()]));
        let down =
            spec(json!({"self": "l", "nodes": [], "rollback": "step_down", "rollback_peer": 1}));
        assert!(apply_args(&down, Some("/dev/vdb")).unwrap().ends_with(&[
            "--rollback".to_string(),
            "step-down".to_string(),
            "--rollback-peer".to_string(),
            "1".to_string()
        ]));
    }

    #[test]
    fn a_value_out_of_form_applies_nothing() {
        for bad in [
            json!({"self": "lake 2", "nodes": []}),
            json!({"self": "l", "nodes": [{"name": "a:b", "node_id": 0, "address": "10.0.0.1"}]}),
            json!({"self": "l", "nodes": [{"name": "a", "node_id": 40, "address": "10.0.0.1"}]}),
            json!({"self": "l", "nodes": [], "address": "10.0.0.50"}),
            json!({"self": "l", "nodes": [], "address": "fe80::1/64"}),
            json!({"self": "l", "nodes": [], "rollback": "sideways"}),
            json!({"self": "l", "nodes": [], "rollback": "take", "rollback_peer": 40}),
        ] {
            assert!(
                apply_args(&spec(bad.clone()), Some("/dev/vdb")).is_none(),
                "{bad}"
            );
        }
    }

    #[test]
    fn the_answer_may_carry_the_lake() {
        let a = json!({"revision": "r", "lake": {"self": "lake-1", "nodes": []}});
        assert_eq!(spec_from(&a).unwrap().me, "lake-1");
        assert!(spec_from(&json!({"revision": "r"})).is_none());
    }

    #[test]
    fn the_report_carries_the_role_backups_room() {
        let status = json!({"version": 1, "fs_bytes": 100, "fs_free_bytes": 40});
        let with = with_backup_room(status.clone(), Some((1000, 300)));
        assert_eq!(with["backups_bytes"], 1000);
        assert_eq!(with["backups_free_bytes"], 300);
        assert_eq!(with["fs_bytes"], 100);
        let unknown = with_backup_room(status, None);
        assert!(unknown["backups_bytes"].is_null());
        assert!(unknown["backups_free_bytes"].is_null());
        assert_eq!(with_backup_room(json!(null), Some((1, 1))), json!(null));
    }

    #[test]
    fn the_room_is_read_where_the_first_dump_will_go() {
        let dir = std::env::temp_dir().join(format!("qd-room-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (size, free) = backup_room(&dir.join("backups/not-yet")).unwrap();
        assert!(size > 0 && free <= size);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
