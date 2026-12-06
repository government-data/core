//! What a new machine is installed with (decision 0029, and 0066 step 11):
//! the join script and the installation's CA, each with its SHA-256.

use crate::domain::RepositoryError;

/// A file a machine is installed with, and the SHA-256 of its bytes
/// (lowercase hex), except for the CA, whose SHA-256 is that of its DER:
/// the fingerprint `server ca-init` prints and the node agent checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallFile {
    pub body: String,
    pub sha256: String,
}

/// Port: the files of this version of the installation.
pub trait InstallFiles: Send + Sync {
    /// `join.sh`, which the join command downloads and checks.
    fn script(&self) -> InstallFile;

    /// The installation's CA certificate, PEM; `None` without one.
    fn ca(&self) -> Option<InstallFile>;
}

/// Which lake a pair of root keys is for: the replica, or a pool by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lake {
    Replica,
    Pool(String),
}

/// The main lake, the replication's source (0066 step 11, the user's
/// ruling 1 of 2026-11-13): its root keys are kept as `pool:main`.
pub const MAIN_POOL: &str = "main";

impl Lake {
    /// The main lake, [`MAIN_POOL`].
    pub fn main() -> Self {
        Self::Pool(MAIN_POOL.into())
    }

    /// From its stored key; `None` for one that is neither.
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "replica" => Some(Self::Replica),
            _ => key
                .strip_prefix("pool:")
                .filter(|n| !n.is_empty())
                .map(|n| Self::Pool(n.into())),
        }
    }

    /// As stored: `replica`, or `pool:<name>`.
    pub fn key(&self) -> String {
        match self {
            Self::Replica => "replica".into(),
            Self::Pool(name) => format!("pool:{name}"),
        }
    }
}

/// RustFS's root keys of a lake (0066 step 11, the user's ruling of
/// 2026-11-13): made by the application, the same for every node of the
/// lake, given to a node against its join token. Never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct LakeRootKeys {
    pub access_key: String,
    pub secret_key: String,
}

impl std::fmt::Debug for LakeRootKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LakeRootKeys(…)")
    }
}

/// Port: the lakes' root keys, made the first time they are asked for and
/// kept sealed; the same afterwards.
#[async_trait::async_trait]
pub trait LakeRootKeyStore: Send + Sync {
    async fn keys(&self, lake: &Lake) -> Result<LakeRootKeys, RepositoryError>;
}
