//! The node agent (decisions 0029, 0030, 0066): the machine's key and
//! certificate, gotten with its join token and renewed with the certificate
//! it has, with no person involved. The logic is here, behind ports; the
//! binary `qd-node` (`main.rs`) only reads its settings and wires them.
//!
//! - [`cert`]: the key, the signing request, a certificate's dates and the
//!   CA's fingerprint;
//! - [`store`]: the files, written aside and renamed;
//! - [`plan`]: what to do next, pure;
//! - [`api`]: the join, renew and recover calls as a port, and what each
//!   answer means; [`http`] makes them over HTTPS;
//! - [`recover`]: an expired certificate's proof (core decision 0099);
//! - [`config`]: the settings;
//! - [`ports`]: the clock and the commands (the hook, held mode's check);
//! - [`agent`]: the loop that does what [`plan`] decides;
//! - [`restart`]: what a restart through a hold does: the command, the
//!   wait and the release; [`restart::identity`], the certificate in use;
//! - [`registry`]: on a cluster's machine, the registry token for its role
//!   and the pull of its images (quality-sdk decision 0013);
//! - [`machine_copies`]: each role module's copy of the machine's
//!   certificate, owned by the uid its containers run as;
//! - [`role_volumes`]: a role's named volumes, made for the uid its
//!   containers run as before they start;
//! - [`rollout`]: a release taken within a minute of the core's revision
//!   changing, and what the machine runs reported back;
//! - [`role_backup`]: a role's critical volume dumped on the machine before
//!   an update, checked and kept (quality-sdk decision 0020);
//! - [`self_update`]: it replaces itself with the qd-node the core offers,
//!   and its unit's guard puts the previous one back when the new one does
//!   not start (gap 6 of the update tests);
//! - [`clock`]: the machine's clock and its time service's state, in its
//!   role-state report;
//! - [`metrics`]: its metrics, renewals by result and the certificate's
//!   end (decision 0071), on a labelled port (decision 0102).

/// The `service` of its log lines (decision 0026): `logging::init`'s name.
pub const SERVICE: &str = "node-agent";

pub mod agent;
pub mod api;
pub mod cert;
pub mod clock;
pub mod config;
pub mod http;
pub mod lake_drbd;
pub mod machine_copies;
pub mod metrics;
pub mod plan;
pub mod ports;
pub mod recover;
pub mod registry;
pub mod renew_request;
pub mod repoint;
pub mod restart;
pub mod revoked;
pub mod role_backup;
pub mod role_files;
pub mod role_hosts;
pub mod role_volumes;
pub mod rollout;
pub mod self_update;
pub mod store;

#[cfg(test)]
pub(crate) mod testing {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A directory of its own for a test, removed when it ends.
    pub(crate) struct TempDir(PathBuf);

    impl TempDir {
        pub(crate) fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("node-agent-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        pub(crate) fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            if std::fs::remove_dir_all(&self.0).is_err() {
                // A folder its owner closed (a machine copy's 0500).
                open(&self.0);
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    fn open(dir: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                open(&e.path());
            }
        }
    }
}
