//! A copy of the lake kept apart as an update's rollback point (the user's
//! ruling of 2026-12-13): when another lake machine holds an up-to-date
//! copy, the lake is not dumped before an update; that copy is disconnected
//! instead and stays as it was while the update runs, then reconnects and
//! catches up. When the update is restored, that copy takes the lake back
//! and the machine that held it syncs from it, its writes of the update
//! discarded. Each node's part is kept beside it ([`DrbdRollback`]) and
//! moved on from what the nodes report (`qd-lake-drbd status`).
//!
//! What a node's report says of its DRBD connections is read here.

/// A node's part in an update's rollback point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrbdRollback {
    /// Asked to disconnect from every peer and keep its promoter off.
    Aside,
    /// It reported itself disconnected: the rollback point.
    Apart,
    /// The update is restored: it takes the lake (promoted by force, its
    /// quorum off until the next layout).
    Take,
    /// The update is restored: it holds the lake and steps down, its
    /// connection to the copy kept closed.
    StepDown,
    /// The copy took the lake: it connects to it again, discarding its own
    /// writes since the copy was set apart, and syncs from it.
    Rejoin,
}

impl DrbdRollback {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Aside => "aside",
            Self::Apart => "apart",
            Self::Take => "take",
            Self::StepDown => "step_down",
            Self::Rejoin => "rejoin",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "aside" => Some(Self::Aside),
            "apart" => Some(Self::Apart),
            "take" => Some(Self::Take),
            "step_down" => Some(Self::StepDown),
            "rejoin" => Some(Self::Rejoin),
            _ => None,
        }
    }

    /// The copy kept apart (asked, or apart).
    pub fn kept_apart(self) -> bool {
        matches!(self, Self::Aside | Self::Apart)
    }
}

/// Each DRBD connection a node's report lists: the peer's name and DRBD's
/// connection state (`Connected`, `Connecting`, `StandAlone`…).
pub fn reported_connections(report: &serde_json::Value) -> Vec<(String, String)> {
    let Some(resource) = report
        .get("drbd")
        .and_then(serde_json::Value::as_array)
        .and_then(|r| r.first())
    else {
        return Vec::new();
    };
    resource
        .get("connections")
        .and_then(serde_json::Value::as_array)
        .map(|cs| {
            cs.iter()
                .filter_map(|c| {
                    let name = c.get("name")?.as_str()?;
                    let state = c.get("connection-state")?.as_str()?;
                    Some((name.to_string(), state.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Whether the node is connected to `peer` now.
pub fn reported_connected_to(report: &serde_json::Value, peer: &str) -> bool {
    reported_connections(report)
        .iter()
        .any(|(name, state)| name == peer && state == "Connected")
}

/// Whether the node's resource is up and connected to no peer.
pub fn reported_apart(report: &serde_json::Value) -> bool {
    super::lake_drbd::reported_up(report)
        && report.get("drbd").is_some_and(serde_json::Value::is_array)
        && reported_connections(report)
            .iter()
            .all(|(_, state)| state != "Connected")
}

/// Whether the lake's file system is mounted on the node.
pub fn reported_mounted(report: &serde_json::Value) -> bool {
    report.get("mounted").and_then(serde_json::Value::as_bool) == Some(true)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn report(states: &[(&str, &str)]) -> serde_json::Value {
        let connections: Vec<_> = states
            .iter()
            .map(|(n, s)| json!({ "name": n, "connection-state": s }))
            .collect();
        json!({ "role": "Secondary", "drbd": [ { "name": "qd-lake", "connections": connections } ] })
    }

    #[test]
    fn a_node_is_apart_when_no_connection_is_up() {
        let apart = report(&[("lake-1", "StandAlone"), ("qd-master", "StandAlone")]);
        assert!(reported_apart(&apart));
        let half = report(&[("lake-1", "Connecting"), ("qd-master", "Connected")]);
        assert!(!reported_apart(&half));
        assert!(reported_connected_to(&half, "qd-master"));
        assert!(!reported_connected_to(&half, "lake-1"));
        assert!(!reported_apart(&json!({ "role": null, "drbd": null })));
    }

    #[test]
    fn every_part_reads_back() {
        for r in [
            DrbdRollback::Aside,
            DrbdRollback::Apart,
            DrbdRollback::Take,
            DrbdRollback::StepDown,
            DrbdRollback::Rejoin,
        ] {
            assert_eq!(DrbdRollback::parse(r.as_str()), Some(r));
        }
        assert_eq!(DrbdRollback::parse("other"), None);
        assert!(DrbdRollback::Apart.kept_apart() && !DrbdRollback::Take.kept_apart());
    }
}
