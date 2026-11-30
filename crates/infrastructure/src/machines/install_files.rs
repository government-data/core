//! The files a new machine is installed with (decision 0029, 0066 step 11),
//! embedded at build: `infra/join/join.sh`, each role's compose file, the
//! entrypoints it names and its Alloy configuration (decision 0071), with
//! the SHA-256 of their bytes, and the
//! installation's CA with its fingerprint (the SHA-256 of its DER, as
//! `server ca-init` prints it and the node agent checks it).
//!
//! `join.sh` names the SHA-256 of each file it downloads, so the command's
//! one hash of the script covers them too; a test keeps them in step.

use auth_gateway::{InstallFile, InstallFiles, MachineRole};
use sha2::{Digest, Sha256};

use crate::ca::{sha256_fingerprint, CaError};

/// `infra/join/join.sh`.
pub const JOIN_SCRIPT: &str = include_str!("../../../../infra/join/join.sh");

/// What `join.sh` names as the node agent's SHA-256 until the installation
/// serving it fills it in ([`EmbeddedInstallFiles::with_node_sha256`]).
pub(crate) const NODE_SHA256_PLACEHOLDER: &str = "@QD_NODE_SHA256@";

/// `infra/rustfs/replica/docker-compose.yml`, the lake replica's.
pub const LAKE_REPLICA_COMPOSE: &str =
    include_str!("../../../../infra/rustfs/replica/docker-compose.yml");

/// `infra/rustfs/pool/docker-compose.yml`, a lake pool node's.
pub const LAKE_POOL_COMPOSE: &str =
    include_str!("../../../../infra/rustfs/pool/docker-compose.yml");

/// `infra/rustfs/proxy/entrypoint.sh`, served to a pool node as
/// `lake-proxy.sh`, its replication's proxy.
pub const LAKE_PROXY_ENTRYPOINT: &str =
    include_str!("../../../../infra/rustfs/proxy/entrypoint.sh");

/// `infra/rustfs/tls/entrypoint.sh`, served as `rustfs-tls.sh`.
pub const RUSTFS_TLS_ENTRYPOINT: &str = include_str!("../../../../infra/rustfs/tls/entrypoint.sh");

/// `infra/rustfs/gate/entrypoint.sh`, served as `lake-gate.sh`.
pub const LAKE_GATE_ENTRYPOINT: &str = include_str!("../../../../infra/rustfs/gate/entrypoint.sh");

/// `infra/observability/alloy/lake.alloy`, a lake pool node's Alloy, served
/// as `lake.alloy`.
pub const LAKE_ALLOY: &str = include_str!("../../../../infra/observability/alloy/lake.alloy");

/// `infra/observability/alloy/lake-replica.alloy`, the lake replica's
/// Alloy, served as `lake-replica.alloy`.
pub const LAKE_REPLICA_ALLOY: &str =
    include_str!("../../../../infra/observability/alloy/lake-replica.alloy");

/// The SHA-256 of `bytes`, lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// [`InstallFiles`] from what was embedded at build, and the CA given at
/// start.
#[derive(Debug, Clone)]
pub struct EmbeddedInstallFiles {
    script: InstallFile,
    replica: InstallFile,
    pool: InstallFile,
    lake_proxy: InstallFile,
    rustfs_tls: InstallFile,
    lake_gate: InstallFile,
    replica_alloy: InstallFile,
    lake_alloy: InstallFile,
    ca: Option<InstallFile>,
}

impl EmbeddedInstallFiles {
    /// With the installation's CA certificate (PEM), if it has one.
    pub fn new(ca_pem: Option<&str>) -> Result<Self, CaError> {
        let ca = match ca_pem {
            Some(pem) => Some(InstallFile {
                body: pem.to_string(),
                sha256: sha256_fingerprint(pem)?,
            }),
            None => None,
        };
        Ok(Self {
            script: embedded(JOIN_SCRIPT),
            replica: embedded(LAKE_REPLICA_COMPOSE),
            pool: embedded(LAKE_POOL_COMPOSE),
            lake_proxy: embedded(LAKE_PROXY_ENTRYPOINT),
            rustfs_tls: embedded(RUSTFS_TLS_ENTRYPOINT),
            lake_gate: embedded(LAKE_GATE_ENTRYPOINT),
            replica_alloy: embedded(LAKE_REPLICA_ALLOY),
            lake_alloy: embedded(LAKE_ALLOY),
            ca,
        })
    }
}

impl EmbeddedInstallFiles {
    /// `join.sh` naming `sha256` as the node agent's (R3 of 2026-11-29:
    /// the script checks the `qd-node` it downloads against it), so the
    /// command's one hash of the script covers the agent too.
    #[must_use]
    pub fn with_node_sha256(mut self, sha256: &str) -> Self {
        self.script = embedded(&JOIN_SCRIPT.replace(NODE_SHA256_PLACEHOLDER, sha256));
        self
    }
}

fn embedded(body: &str) -> InstallFile {
    InstallFile {
        body: body.to_string(),
        sha256: sha256_hex(body.as_bytes()),
    }
}

impl InstallFiles for EmbeddedInstallFiles {
    fn script(&self) -> InstallFile {
        self.script.clone()
    }

    fn compose(&self, role: MachineRole) -> Option<InstallFile> {
        match role {
            MachineRole::LakeReplica => Some(self.replica.clone()),
            MachineRole::Lake => Some(self.pool.clone()),
            _ => None,
        }
    }

    fn file(&self, role: MachineRole, name: &str) -> Option<InstallFile> {
        let lake = matches!(role, MachineRole::LakeReplica | MachineRole::Lake);
        match name {
            "rustfs-tls.sh" if lake => Some(self.rustfs_tls.clone()),
            "lake-gate.sh" if lake => Some(self.lake_gate.clone()),
            "lake-proxy.sh" if role == MachineRole::Lake => Some(self.lake_proxy.clone()),
            "lake.alloy" if role == MachineRole::Lake => Some(self.lake_alloy.clone()),
            "lake-replica.alloy" if role == MachineRole::LakeReplica => {
                Some(self.replica_alloy.clone())
            }
            _ => None,
        }
    }

    fn ca(&self) -> Option<InstallFile> {
        self.ca.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ca::{Ca, DEFAULT_CA_VALIDITY};

    #[test]
    fn the_hashes_are_those_of_the_embedded_bytes() {
        let files = EmbeddedInstallFiles::new(None).unwrap();
        let script = files.script();
        assert_eq!(script.body, JOIN_SCRIPT);
        assert_eq!(script.sha256, sha256_hex(JOIN_SCRIPT.as_bytes()));
        assert_eq!(script.sha256.len(), 64);
        let replica = files.compose(MachineRole::LakeReplica).unwrap();
        assert_eq!(replica.sha256, sha256_hex(LAKE_REPLICA_COMPOSE.as_bytes()));
        let tls = files.file(MachineRole::LakeReplica, "rustfs-tls.sh");
        assert_eq!(tls.unwrap().body, RUSTFS_TLS_ENTRYPOINT);
        let gate = files.file(MachineRole::LakeReplica, "lake-gate.sh");
        assert_eq!(gate.unwrap().body, LAKE_GATE_ENTRYPOINT);
        assert_eq!(files.file(MachineRole::TrinoWorker, "rustfs-tls.sh"), None);
        assert_eq!(files.file(MachineRole::LakeReplica, "compose.yml"), None);
        assert_eq!(files.file(MachineRole::LakeReplica, "../join.sh"), None);
        let pool = files.compose(MachineRole::Lake).unwrap();
        assert_eq!(pool.sha256, sha256_hex(LAKE_POOL_COMPOSE.as_bytes()));
        let proxy = files.file(MachineRole::Lake, "lake-proxy.sh").unwrap();
        assert_eq!(proxy.body, LAKE_PROXY_ENTRYPOINT);
        assert!(files.file(MachineRole::Lake, "rustfs-tls.sh").is_some());
        assert_eq!(files.file(MachineRole::LakeReplica, "lake-proxy.sh"), None);
        assert_eq!(files.file(MachineRole::Lake, "worker.alloy"), None);
        let alloy = files.file(MachineRole::LakeReplica, "lake-replica.alloy");
        assert_eq!(alloy.unwrap().body, LAKE_REPLICA_ALLOY);
        assert_eq!(files.file(MachineRole::Lake, "lake-replica.alloy"), None);
        let alloy = files.file(MachineRole::Lake, "lake.alloy").unwrap();
        assert_eq!(alloy.sha256, sha256_hex(LAKE_ALLOY.as_bytes()));
        assert_eq!(files.file(MachineRole::LakeReplica, "lake.alloy"), None);
        assert_eq!(files.compose(MachineRole::TrinoWorker), None);
        assert_eq!(files.compose(MachineRole::App), None);
        assert_eq!(files.ca(), None);
        // A known vector: the SHA-256 of "abc".
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn the_ca_is_given_with_the_fingerprint_the_agent_checks() {
        let made = Ca::create("test", DEFAULT_CA_VALIDITY).unwrap();
        let files = EmbeddedInstallFiles::new(Some(&made.cert_pem)).unwrap();
        let ca = files.ca().unwrap();
        assert_eq!(ca.body, made.cert_pem);
        assert_eq!(ca.sha256, sha256_fingerprint(&made.cert_pem).unwrap());
        assert!(EmbeddedInstallFiles::new(Some("not a certificate")).is_err());
    }

    #[test]
    fn the_script_names_the_node_agent_s_hash_once_filled_in() {
        let named = |files: &EmbeddedInstallFiles| -> Vec<String> {
            files
                .script()
                .body
                .lines()
                .filter_map(|l| l.strip_prefix("QD_NODE_SHA256="))
                .map(str::to_string)
                .collect()
        };
        let bare = EmbeddedInstallFiles::new(None).unwrap();
        assert_eq!(named(&bare), [NODE_SHA256_PLACEHOLDER]);
        let sha = sha256_hex(b"qd-node");
        let filled = bare.with_node_sha256(&sha);
        assert_eq!(named(&filled), std::slice::from_ref(&sha));
        let script = filled.script();
        assert_eq!(script.sha256, sha256_hex(script.body.as_bytes()));
    }
}
