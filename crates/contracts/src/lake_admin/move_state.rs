//! The lake's one-time move into pools and a rebalance across pools (core
//! decision 0110): `GET /move/inventory`, `PUT|DELETE /move/replication`,
//! `POST /move/present`, `POST /move/settle`, `POST /rebalance/start|stop`,
//! `GET /rebalance/status`. The move's source is the lake of one drive (a
//! DRBD lake's RustFS); its target, a pool of four machines of one drive
//! each, a deployment of its own until the core points `qd-lake` at it.

use serde::{Deserialize, Serialize};

use super::BASE;

/// `GET`: [`MoveInventory`].
pub fn move_inventory_path() -> String {
    format!("{BASE}/move/inventory")
}

/// `PUT` (start) and `DELETE` (stop) on the move's source: the site
/// replication with the target; answers [`MoveReplication`].
pub fn move_replication_path() -> String {
    format!("{BASE}/move/replication")
}

/// `POST` with [`MoveKeys`] on the target: [`MoveKeys`] of those not there.
pub fn move_present_path() -> String {
    format!("{BASE}/move/present")
}

/// `POST` with [`MoveSettle`] on the target: [`MoveSettled`].
pub fn move_settle_path() -> String {
    format!("{BASE}/move/settle")
}

/// `POST`: [`Rebalance`] once started.
pub fn rebalance_start_path() -> String {
    format!("{BASE}/rebalance/start")
}

/// `GET`: [`Rebalance`].
pub fn rebalance_status_path() -> String {
    format!("{BASE}/rebalance/status")
}

/// `POST`: [`Rebalance`] once asked to stop.
pub fn rebalance_stop_path() -> String {
    format!("{BASE}/rebalance/stop")
}

/// What a lake holds, for the move's comparison and its settling: each
/// bucket (objects and bytes of the current versions, the hidden table
/// files left out), its rules, and each Iceberg table's current metadata.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MoveInventory {
    pub buckets: Vec<BucketInventory>,
    pub tables: Vec<TableLocation>,
    /// Whether the lake runs a site replication now.
    pub replicating: bool,
}

/// One bucket of a lake.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BucketInventory {
    pub name: String,
    pub objects: u64,
    pub bytes: u64,
    pub versioning: bool,
    /// Its object lock configuration (S3's XML), when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock: Option<String>,
    /// Its lifecycle (S3's XML), when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle: Option<String>,
}

/// One Iceberg table of the warehouse: its namespace, name and current
/// `metadata-location` (`s3://<warehouse>/…`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableLocation {
    pub warehouse: String,
    pub namespace: String,
    pub name: String,
    pub location: String,
}

/// The site replication as it stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveReplication {
    pub replicating: bool,
}

/// Object keys, `<bucket>/<key>`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MoveKeys {
    pub keys: Vec<String>,
}

/// What the move's target is to hold once the replication is removed: the
/// source's buckets' rules and tables.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MoveSettle {
    pub buckets: Vec<BucketInventory>,
    pub tables: Vec<TableLocation>,
}

/// What settling did.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MoveSettled {
    /// Tables registered now or already there at the same location.
    pub registered: u64,
    /// `<namespace>.<name>: <why>` for each table that is not.
    pub failed: Vec<String>,
    /// `<bucket> <rule>` for each rule applied again.
    pub applied: Vec<String>,
}

/// A rebalance across the lake's pools, as RustFS says it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Rebalance {
    /// Whether one was ever started (RustFS answers 404 before).
    pub started: bool,
    /// Whether one moves objects now.
    pub running: bool,
    pub pools: Vec<RebalancePool>,
}

/// One pool in a rebalance.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RebalancePool {
    pub index: u32,
    /// RustFS's word: `Started`, `Completed`, `Stopped`, `None`, ….
    pub status: String,
    /// Share of the pool used, 0 to 1.
    pub used: f64,
    pub objects_moved: u64,
    pub bytes_moved: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_wire_reads_as_the_adapter_writes_it() {
        let inv = MoveInventory {
            buckets: vec![BucketInventory {
                name: "qd-lake".into(),
                objects: 3,
                bytes: 30,
                versioning: true,
                lock: None,
                lifecycle: Some("<LifecycleConfiguration/>".into()),
            }],
            tables: vec![TableLocation {
                warehouse: "qd-lake".into(),
                namespace: "bronze".into(),
                name: "t".into(),
                location: "s3://qd-lake/m.json".into(),
            }],
            replicating: true,
        };
        let wire = json!({"buckets": [{"name": "qd-lake", "objects": 3, "bytes": 30,
            "versioning": true, "lifecycle": "<LifecycleConfiguration/>"}],
            "tables": [{"warehouse": "qd-lake", "namespace": "bronze", "name": "t",
            "location": "s3://qd-lake/m.json"}], "replicating": true});
        assert_eq!(serde_json::to_value(&inv).unwrap(), wire);
        assert_eq!(serde_json::from_value::<MoveInventory>(wire).unwrap(), inv);
        let r = Rebalance {
            started: true,
            running: false,
            pools: vec![RebalancePool {
                index: 0,
                status: "Completed".into(),
                used: 0.5,
                objects_moved: 2,
                bytes_moved: 20,
            }],
        };
        let wire = json!({"started": true, "running": false, "pools": [{"index": 0,
            "status": "Completed", "used": 0.5, "objects_moved": 2, "bytes_moved": 20}]});
        assert_eq!(serde_json::to_value(&r).unwrap(), wire);
    }
}
