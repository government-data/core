//! What a new machine is installed with (decision 0029; 0066 step 11; R3
//! of 2026-11-29): one link fetched with `curl`, checked by hashes, whose
//! script installs the node agent. The script and the CA are anyone's (the
//! command checks both by their hashes); a role's files and values come
//! from its module once the machine is approved.
//!
//! The command Settings shows is built here, from the same files and hashes
//! the routes serve, so the screen and the script cannot disagree.

use std::sync::Arc;

use auth_gateway::{InstallFile, InstallFiles, MachineRole};

use super::{IssuedJoinToken, MachinesService};

/// The installation's files and where it is.
#[derive(Clone)]
pub(super) struct Install {
    files: Arc<dyn InstallFiles>,
    /// `https://<domain>`, without a trailing slash; `None` when the
    /// public address is not HTTPS or cannot be quoted in a command: no
    /// command is made then, as the token never travels unencrypted.
    public_url: Option<String>,
    /// The master's internal entry point, `https://<INTERNAL_DOMAIN>/api`,
    /// given to `join.sh` as `--internal-url`; without it no command.
    internal_url: Option<String>,
    /// The node agent `join.sh` downloads (R3 of 2026-11-29).
    node: Option<NodeBinary>,
    /// The master's address (`QD_CORE_ADDRESS`), which the joining machine
    /// reaches it by: the command's download goes there, and `join.sh`
    /// writes the master's names that do not resolve there at it
    /// (`--master-address`), so no DNS entry is needed (manual install of
    /// 2026-12-15). `None`: the names must resolve, as before.
    master_address: Option<std::net::IpAddr>,
    /// The lake's DRBD tool and kit (core decision 0109).
    lake: LakeFiles,
}

/// What a lake machine installs for its one disk under DRBD (core decision
/// 0109): the tool `qd-lake-drbd`, and the kit, LINBIT's packages with
/// their `SHA256SUMS`; each served with its SHA-256, which `join.sh`
/// names.
#[derive(Debug, Clone, Default)]
pub struct LakeFiles {
    pub tool: Option<NodeBinary>,
    /// The kit's files by name, `SHA256SUMS` among them.
    pub kit: std::collections::BTreeMap<String, NodeBinary>,
}

/// The kit's list of hashes, whose own SHA-256 `join.sh` names.
pub const LAKE_KIT_SUMS: &str = "SHA256SUMS";

/// The node agent's binary as the API serves it, with its SHA-256.
#[derive(Clone, PartialEq, Eq)]
pub struct NodeBinary {
    pub bytes: Arc<Vec<u8>>,
    /// Lowercase hex.
    pub sha256: String,
}

impl std::fmt::Debug for NodeBinary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeBinary")
            .field("len", &self.bytes.len())
            .field("sha256", &self.sha256)
            .finish()
    }
}

/// Why a role's compose file was not given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallFileError {
    /// No token, or one unknown, used, expired or for another role: one
    /// answer for all.
    Refused,
    /// The role has no compose file yet.
    NotFound,
    /// This API serves no installation files.
    Unavailable,
    Backend(String),
}

/// What Settings shows to add a machine: the command, ready to copy, and
/// the hashes in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinCommand {
    /// Where the command downloads `join.sh` from.
    pub script_url: String,
    pub script_sha256: String,
    /// The CA's fingerprint, the SHA-256 of its DER.
    pub ca_sha256: String,
    /// The command, holding the token.
    pub command: String,
}

/// The file name the command saves the script as.
const SCRIPT_FILE: &str = "qd-join.sh";

impl MachinesService {
    /// With the files a machine is installed with and the installation's
    /// public address
    /// (`APP_PUBLIC_URL`, where the API is under `/api`).
    pub fn with_install(mut self, files: Arc<dyn InstallFiles>, public_url: &str) -> Self {
        self.install = Some(Install {
            files,
            public_url: command_url(public_url),
            internal_url: None,
            node: None,
            master_address: None,
            lake: LakeFiles::default(),
        });
        self
    }

    /// With the master's machine name (`INTERNAL_DOMAIN`), whose internal
    /// entry point the joined machines renew and pull on, and the node
    /// agent `join.sh` installs; ignored before [`Self::with_install`].
    pub fn with_join_agent(
        mut self,
        internal_name: Option<&str>,
        node: Option<NodeBinary>,
    ) -> Self {
        if let Some(install) = self.install.as_mut() {
            install.internal_url =
                internal_name.and_then(|n| command_url(&format!("https://{}/api", n.trim())));
            install.node = node;
        }
        self
    }

    /// With the master's address (`QD_CORE_ADDRESS`), carried by the join
    /// command; an empty or unreadable one is none. Ignored before
    /// [`Self::with_install`].
    pub fn with_master_address(mut self, address: Option<&str>) -> Self {
        if let Some(install) = self.install.as_mut() {
            install.master_address = address.and_then(|a| a.trim().parse().ok());
        }
        self
    }

    /// The node agent `join.sh` downloads: anyone's (the script checks it).
    pub fn node_binary(&self) -> Option<NodeBinary> {
        self.install.as_ref()?.node.clone()
    }

    /// With the lake's DRBD tool and kit; ignored before
    /// [`Self::with_install`].
    pub fn with_lake_files(mut self, lake: LakeFiles) -> Self {
        if let Some(install) = self.install.as_mut() {
            install.lake = lake;
        }
        self
    }

    /// The tool `qd-lake-drbd`: anyone's (the script checks it).
    pub fn lake_tool(&self) -> Option<NodeBinary> {
        self.install.as_ref()?.lake.tool.clone()
    }

    /// A file of the lake kit by name: anyone's (checked against
    /// `SHA256SUMS`, whose hash the script names).
    pub fn lake_kit_file(&self, name: &str) -> Option<NodeBinary> {
        self.install.as_ref()?.lake.kit.get(name).cloned()
    }

    /// `join.sh` and its SHA-256: anyone's.
    pub fn join_script(&self) -> Option<InstallFile> {
        self.install.as_ref().map(|i| i.files.script())
    }

    /// The installation's CA and its fingerprint: anyone's.
    pub fn install_ca(&self) -> Option<InstallFile> {
        self.install.as_ref().and_then(|i| i.files.ca())
    }

    /// The command that installs the machine `issued` is for, with every
    /// hash in it; `None` when there is nothing to install it with: no CA,
    /// no node agent, no internal name or no HTTPS public address. Any
    /// role but the master's own gets one (R3 of 2026-11-29: its files
    /// come from the module that declares it, once the machine is
    /// approved).
    pub fn join_command(&self, issued: &IssuedJoinToken) -> Option<JoinCommand> {
        let install = self.install.as_ref()?;
        let url = install.public_url.as_deref()?;
        let internal = install.internal_url.as_deref()?;
        install.node.as_ref()?;
        if matches!(issued.role, MachineRole::App | MachineRole::Updater) {
            return None;
        }
        let ca = install.files.ca()?;
        let script = install.files.script();
        let script_url = format!("{url}/api/install/join.sh");
        // `-k`: the script is checked by its SHA-256 right after, so its
        // download's TLS adds nothing, and a web certificate the
        // installation's own CA signs (no public one, no ACME) would stop it.
        // A lake pool's node (only a pool's token names one) keeps the
        // older drives, each blank disk XFS (core decision 0108), which the
        // script takes only when asked: its default is the lake's one disk
        // under DRBD (0109), which a pool never is.
        let drives = if issued.node.is_some() {
            "QD_JOIN_LAKE_DRIVES=xfs "
        } else {
            ""
        };
        // The master's address: the download connects there whatever the
        // public name resolves to (or with no DNS entry for it), and the
        // script writes the names that do not resolve.
        let (connect, master) = match install.master_address {
            Some(std::net::IpAddr::V4(a)) => (
                format!(" --connect-to '::{a}:'"),
                format!(" --master-address '{a}'"),
            ),
            Some(std::net::IpAddr::V6(a)) => (
                format!(" --connect-to '::[{a}]:'"),
                format!(" --master-address '{a}'"),
            ),
            None => (String::new(), String::new()),
        };
        let command = format!(
            "curl -fsSk --proto '=https'{connect} -o {SCRIPT_FILE} '{script_url}' \\\n\
             && echo '{sha}  {SCRIPT_FILE}' | sha256sum -c - \\\n\
             && {drives}sh {SCRIPT_FILE} --url '{url}' --internal-url '{internal}' \\\n\
             \x20    --role {role} --ca-sha256 '{ca}' --token '{token}'{name}{master}",
            sha = script.sha256,
            role = issued.role.as_str(),
            ca = ca.sha256,
            token = issued.token,
            // A lake pool's token is for one node: the machine joins under
            // that name (its peers reach it so).
            name = issued
                .node
                .as_deref()
                .map(|n| format!(" --name '{n}'"))
                .unwrap_or_default(),
        );
        Some(JoinCommand {
            script_url,
            script_sha256: script.sha256,
            ca_sha256: ca.sha256,
            command,
        })
    }
}

/// `url` without a trailing slash, if it is HTTPS and every character can
/// stand in single quotes in a shell command.
fn command_url(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches('/');
    let rest = url.strip_prefix("https://")?;
    let safe = |c: char| c.is_ascii_alphanumeric() || ".-:/_~".contains(c);
    (!rest.is_empty() && rest.chars().all(safe)).then(|| url.to_string())
}
