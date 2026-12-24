//! A lake's pools as the lake has them now, and taking one out
//! (decommission): `GET /pools/state`, `POST /pools/decommission`, `POST
//! /pools/decommission/cancel` (core decision 0108, Open: a pool's
//! decommission). A pool is named by its nodes, the machines' names, which
//! the core plans and the lake is started with; never by a position, which
//! changes once a pool is out of the list.

use serde::{Deserialize, Serialize};

use super::BASE;

/// `GET`: [`PoolsState`].
pub fn pools_state_path() -> String {
    format!("{BASE}/pools/state")
}

/// `POST` with [`PoolRef`]: the pool's [`PoolState`] once asked.
pub fn pool_decommission_path() -> String {
    format!("{BASE}/pools/decommission")
}

/// `POST` with [`PoolRef`]: the pool's [`PoolState`], serving again.
pub fn pool_decommission_cancel_path() -> String {
    format!("{BASE}/pools/decommission/cancel")
}

/// `POST` with [`PoolsReload`]: [`PoolsReloaded`], one step towards the
/// pools asked (core decision 0110, amended for RustFS 1.1.0: its pool
/// maintenance and hot reload switch every running node in place).
pub fn pools_reload_path() -> String {
    format!("{BASE}/pools/reload")
}

/// Every pool the lake must run, in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolsReload {
    pub pools: Vec<PoolSpec>,
}

/// One pool as the core plans it: its nodes in order and each node's
/// drives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolSpec {
    pub nodes: Vec<String>,
    pub drives: u32,
}

/// Where the lake stands after the step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolsReloaded {
    pub state: ReloadState,
    /// Why it waits, in the lake's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// `current`: the lake runs the pools asked; `waiting`: not yet (a node
/// not ready, a commit pending), asked again; `reloaded`: switched now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReloadState {
    Current,
    Waiting,
    Reloaded,
}

/// Which pool: its nodes' names, in any order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolRef {
    pub nodes: Vec<String>,
}

/// `GET /pools/state`: every pool the lake runs, in its order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolsState {
    pub pools: Vec<PoolState>,
}

/// One pool now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolState {
    /// Its place in the lake's list, from 0.
    pub index: u32,
    /// Its nodes' names, in order.
    pub nodes: Vec<String>,
    /// Its drives, every node's together.
    pub drives: u32,
    /// Its drives' space, what is free and what is used, in bytes, as the
    /// lake measures it (raw: before erasure coding).
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub used_bytes: u64,
    /// Where its decommission is.
    pub decommission: Decommission,
    /// With a decommission started: how far it went.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<DecommissionProgress>,
}

/// A pool's decommission: none, under way, or how it ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decommission {
    None,
    Running,
    /// Every object is on the other pools: the pool can leave the list.
    Complete,
    Failed,
    Canceled,
}

/// What a decommission moved, and what it could not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecommissionProgress {
    /// When it started (RFC 3339), if the lake says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    pub objects_moved: u64,
    pub bytes_moved: u64,
    pub objects_failed: u64,
    pub bytes_failed: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_pools_state_reads_as_the_adapter_writes_it() {
        let state = PoolsState {
            pools: vec![PoolState {
                index: 1,
                nodes: vec!["lake-2".into()],
                drives: 4,
                total_bytes: 400,
                free_bytes: 300,
                used_bytes: 100,
                decommission: Decommission::Running,
                progress: Some(DecommissionProgress {
                    started_at: Some("2026-12-09T20:50:07Z".into()),
                    objects_moved: 28,
                    bytes_moved: 6604,
                    objects_failed: 0,
                    bytes_failed: 0,
                }),
            }],
        };
        let wire = json!({"pools": [{
            "index": 1, "nodes": ["lake-2"], "drives": 4,
            "total_bytes": 400, "free_bytes": 300, "used_bytes": 100,
            "decommission": "running",
            "progress": {"started_at": "2026-12-09T20:50:07Z", "objects_moved": 28,
                "bytes_moved": 6604, "objects_failed": 0, "bytes_failed": 0}}]});
        assert_eq!(serde_json::to_value(&state).unwrap(), wire);
        assert_eq!(serde_json::from_value::<PoolsState>(wire).unwrap(), state);
        let none = json!({"index": 0, "nodes": ["lake-1"], "drives": 4, "total_bytes": 1,
            "free_bytes": 1, "used_bytes": 0, "decommission": "none"});
        let read: PoolState = serde_json::from_value(none).unwrap();
        assert_eq!(read.progress, None);
        assert!(pools_state_path().starts_with("/lake-admin/v1/"));
        assert_eq!(
            pool_decommission_cancel_path(),
            "/lake-admin/v1/pools/decommission/cancel"
        );
    }

    #[test]
    fn a_pools_reload_reads_as_the_adapter_writes_it() {
        let asked = PoolsReload {
            pools: vec![PoolSpec {
                nodes: vec!["lake-p1".into(), "lake-p2".into()],
                drives: 1,
            }],
        };
        let wire = json!({"pools": [{"nodes": ["lake-p1", "lake-p2"], "drives": 1}]});
        assert_eq!(serde_json::to_value(&asked).unwrap(), wire);
        let answer: PoolsReloaded =
            serde_json::from_value(json!({"state": "waiting", "detail": "a node"})).unwrap();
        assert_eq!(answer.state, ReloadState::Waiting);
        let current: PoolsReloaded = serde_json::from_value(json!({"state": "current"})).unwrap();
        assert_eq!(current.detail, None);
        assert_eq!(pools_reload_path(), "/lake-admin/v1/pools/reload");
    }
}
