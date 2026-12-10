//! The names a machine's certificate carries (decision 0066 and rulings
//! 71, 82, 90): its own name first, then the names of what it serves on
//! its one port. The CA signs them; `GET /v1/machines` and the registry
//! answer list them, so that each machine's agent can resolve every other
//! machine's names (ruling 106).

use super::MachineRole;

/// The master's name for Dolt, the quality module's catalog (decision
/// 0107), which verifies it against the master's machine certificate.
pub const DOLT_NAME: &str = "dolt";
/// The prefix of a lake machine's name for its admin adapter.
pub const LAKE_ADMIN_PREFIX: &str = "admin.";
/// The lake's stable name (core decision 0109): every lake machine's
/// certificate carries it, and `admin.qd-lake`, so that the lake's clients
/// follow whichever machine holds the lake (its DRBD primary); the core
/// resolves it to the lake's floating address or to that machine.
pub const LAKE_NAME: &str = "qd-lake";
/// The prefixes of the application machine's names: the lake check's,
/// Mimir's, Loki's and the Trino coordinator's.
pub const LAKE_GATE_PREFIX: &str = "lakegate.";
pub const MIMIR_PREFIX: &str = "mimir.";
pub const LOKI_PREFIX: &str = "loki.";
pub const TRINO_PREFIX: &str = "trino.";

impl MachineRole {
    /// The DNS names a certificate of this role for `name` carries, `name`
    /// first.
    pub fn certificate_names(self, name: &str) -> Vec<String> {
        match self {
            Self::App => vec![
                name.to_string(),
                DOLT_NAME.to_string(),
                format!("{LAKE_GATE_PREFIX}{name}"),
                format!("{MIMIR_PREFIX}{name}"),
                format!("{LOKI_PREFIX}{name}"),
                format!("{TRINO_PREFIX}{name}"),
            ],
            Self::Lake | Self::LakeReplica => vec![
                name.to_string(),
                format!("{LAKE_ADMIN_PREFIX}{name}"),
                LAKE_NAME.to_string(),
                format!("{LAKE_ADMIN_PREFIX}{LAKE_NAME}"),
            ],
            _ => vec![name.to_string()],
        }
    }
}
