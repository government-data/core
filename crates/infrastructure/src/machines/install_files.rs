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

/// `infra/lake/qd-lake-drbd`, the lake's DRBD tool (core decision 0109).
pub const LAKE_TOOL: &str = include_str!("../../../../infra/lake/qd-lake-drbd");
/// What `join.sh` names as the tool's SHA-256, and the lake kit's
/// `SHA256SUMS`', until filled in ([`EmbeddedInstallFiles::with_lake`]).
pub(crate) const LAKE_TOOL_PLACEHOLDER: &str = "@QD_LAKE_TOOL_SHA256@";
pub(crate) const LAKE_KIT_PLACEHOLDER: &str = "@QD_LAKE_KIT_SHA256@";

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
    /// The script's text as filled in so far.
    body: String,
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
            script: embedded(&with_lake_tool(JOIN_SCRIPT)),
            body: with_lake_tool(JOIN_SCRIPT),
            ca,
        })
    }
}

/// `script` naming the embedded tool's SHA-256.
fn with_lake_tool(script: &str) -> String {
    script.replace(LAKE_TOOL_PLACEHOLDER, &sha256_hex(LAKE_TOOL.as_bytes()))
}

impl EmbeddedInstallFiles {
    /// `join.sh` naming `sha256` as the node agent's (R3 of 2026-11-29:
    /// the script checks the `qd-node` it downloads against it), so the
    /// command's one hash of the script covers the agent too.
    #[must_use]
    pub fn with_node_sha256(mut self, sha256: &str) -> Self {
        self.body = self.body.replace(NODE_SHA256_PLACEHOLDER, sha256);
        self.script = embedded(&self.body);
        self
    }

    /// `join.sh` naming `sums_sha256` as the lake kit's `SHA256SUMS`' (core
    /// decision 0109): a lake machine installs the kit it checks so.
    #[must_use]
    pub fn with_lake_kit_sha256(mut self, sums_sha256: &str) -> Self {
        self.body = self.body.replace(LAKE_KIT_PLACEHOLDER, sums_sha256);
        self.script = embedded(&self.body);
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
        assert_eq!(script.body, with_lake_tool(JOIN_SCRIPT));
        assert_eq!(script.sha256, sha256_hex(script.body.as_bytes()));
        // The lake's DRBD tool is named by its hash (core decision 0109).
        let tool = format!("QD_LAKE_TOOL_SHA256={}", sha256_hex(LAKE_TOOL.as_bytes()));
        assert!(script.body.lines().any(|l| l == tool), "{tool}");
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
