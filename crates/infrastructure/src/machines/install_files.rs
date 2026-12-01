//! The files a new machine is installed with (decision 0029, 0066 step 11),
//! embedded at build: `infra/join/join.sh` with the SHA-256 of its bytes,
//! and the
//! installation's CA with its fingerprint (the SHA-256 of its DER, as
//! `server ca-init` prints it and the node agent checks it).
//!
//! `join.sh` names the SHA-256 of the node agent it downloads, so the
//! command's one hash of the script covers it too.

use auth_gateway::{InstallFile, InstallFiles};
use sha2::{Digest, Sha256};

use crate::ca::{sha256_fingerprint, CaError};

/// `infra/join/join.sh`.
pub const JOIN_SCRIPT: &str = include_str!("../../../../infra/join/join.sh");

/// What `join.sh` names as the node agent's SHA-256 until the installation
/// serving it fills it in ([`EmbeddedInstallFiles::with_node_sha256`]).
pub(crate) const NODE_SHA256_PLACEHOLDER: &str = "@QD_NODE_SHA256@";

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
