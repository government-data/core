//! qd-node replacing itself (gap 6 of the update tests): the core offers,
//! in its answer of `GET /internal/machines/role-state` (mutual TLS with
//! the machine's certificate, the installation's CA alone trusted), the
//! SHA-256 of the qd-node its own image carries; that image is pinned by
//! digest in the signed release. When it is not the running one's, the
//! node agent downloads it over the same channel (`GET /internal/machines/
//! qd-node`), checks the SHA-256, asks it `version`, keeps the running
//! binary as `self-update/qd-node.prev`, writes `self-update/pending` and
//! renames the new one over its own binary, then ends with
//! [`EXIT_RESTART`] once no role backup is under way ([`WORK`]); systemd
//! starts the new one. A core going back to an earlier release offers the
//! earlier qd-node: it follows the core, never its own idea of newer.
//!
//! The new binary is on trial while `pending` exists: it tells systemd it
//! is ready (`READY=1`) only once it reached the core (an answer of
//! `role-state`), then removes `pending` and writes `replaced`. Its unit's
//! drop-in (`qd-node.service.d/self-update.conf`, written by a qd-node
//! that is not on trial, [`NodeSelf::install_unit`]) makes it
//! `Type=notify` with `TimeoutStartSec`, and runs [`GUARD`] before each
//! start and after each stop: at the third start of a binary that never
//! said it was ready, the guard puts `qd-node.prev` back and writes
//! `rolled-back.new` with why. The previous qd-node, started again, keeps
//! it as `rolled-back`, does not take that binary again, and reports it
//! (`node.failed` in its report), so the update agent fails the update and
//! goes back.
//!
//! A qd-node from before this cannot replace itself: it is replaced by
//! hand once (the guide says how); from then on it follows the core.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;
use sha2::{Digest, Sha256};

use crate::api::CallError;
use crate::cert::Credentials;

/// The exit status of a qd-node that put a new binary in its place: its
/// unit starts it again and takes it as no failure.
pub const EXIT_RESTART: i32 = 75;
/// The folder under `QD_AGENT_DIR` with the previous binary and the records.
pub const DIR: &str = "self-update";
/// How long the new binary has to answer `version`.
const PREFLIGHT: Duration = Duration::from_secs(30);

/// Held while work that must not be cut runs (a role backup stops the
/// role's services): the node agent stops for a new binary only when it
/// holds it.
pub static WORK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The build's tag (`QD_BUILD` when it was compiled).
pub const BUILD: Option<&str> = option_env!("QD_BUILD");

/// Its version as it says it: `0.1.0`, or `0.1.0+<build>`.
pub fn version() -> String {
    match BUILD.filter(|b| !b.trim().is_empty()) {
        Some(b) => format!("{}+{}", env!("CARGO_PKG_VERSION"), b.trim()),
        None => env!("CARGO_PKG_VERSION").to_string(),
    }
}

/// What `qd-node version` prints.
pub fn version_line() -> String {
    format!("qd-node {}", version())
}

/// The guard its unit runs (`start` before each start, `stop` after each
/// stop), independent of either binary. The pending record names the
/// binary (`bin`) and the previous one (`prev`).
pub const GUARD: &str = r#"#!/bin/sh
# qd-node's fall back (gap 6 of the update tests), written by qd-node and
# run by its unit: `start` before each start, `stop` after each stop. While
# a new qd-node is on trial (`pending`), it counts its starts and, at the
# third start of one that never said it was ready, puts the previous binary
# back and writes rolled-back.new. It always exits 0.
set -u
DIR=$(dirname "$0")
PENDING=$DIR/pending
TRIES=2
val() { sed -n "s/^$1=//p" "$PENDING" 2>/dev/null | tail -n 1; }
set_val() {
  { grep -v "^$1=" "$PENDING"; printf '%s=%s\n' "$1" "$2"; } >"$PENDING.tmp" &&
    mv -f "$PENDING.tmp" "$PENDING"
}
[ -f "$PENDING" ] || exit 0
starts=$(val starts)
case "$starts" in '' | *[!0-9]*) starts=0 ;; esac
case "${1:-}" in
start)
  if [ "$starts" -ge "$TRIES" ]; then
    bin=$(val bin) prev=$(val prev)
    if [ -z "$bin" ] || [ ! -f "$prev" ]; then
      echo "qd-node guard: the new qd-node did not start and there is no previous one to put back" >&2
      exit 0
    fi
    cp -p "$prev" "$bin.back" && mv -f "$bin.back" "$bin" || {
      echo "qd-node guard: could not put the previous qd-node back" >&2
      exit 0
    }
    {
      cat "$PENDING"
      printf 'reason=it started %s times without saying it was ready\n' "$starts"
      printf 'back_at=%s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    } >"$DIR/rolled-back.tmp" && mv -f "$DIR/rolled-back.tmp" "$DIR/rolled-back.new"
    echo "qd-node guard: qd-node $(val to_version) did not start $starts times: the previous one is back" >&2
    rm -f "$PENDING"
    exit 0
  fi
  set_val starts $((starts + 1))
  ;;
stop)
  [ "$starts" -ge 1 ] || exit 0
  set_val last_exit "${SERVICE_RESULT:-?}, ${EXIT_CODE:-?} ${EXIT_STATUS:-?}"
  ;;
esac
exit 0
"#;

/// A record in [`DIR`]: `key=value` lines.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Record(Vec<(String, String)>);

impl Record {
    pub fn read(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        Some(Self(
            text.lines()
                .filter_map(|l| l.split_once('='))
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                .collect(),
        ))
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    fn with(mut self, key: &str, value: &str) -> Self {
        self.0
            .push((key.to_string(), value.replace(['\n', '\r'], " ")));
        self
    }

    fn text(&self) -> String {
        self.0.iter().map(|(k, v)| format!("{k}={v}\n")).collect()
    }
}

/// Why a trial ended, with how its last start ended.
pub fn reason(r: &Record) -> String {
    let mut why = r
        .get("reason")
        .unwrap_or("it did not say it was ready")
        .to_string();
    if let Some(exit) = r.get("last_exit").filter(|e| !e.is_empty()) {
        why.push_str(&format!(" (last start: {exit})"));
    }
    why
}

/// What a step with the core's offer did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Nothing to do: it runs that binary, or it refused it before.
    Keep,
    /// It put the offered binary in its place: stop for systemd to start it.
    Restart,
    /// It could not now (the download): asked again in a minute.
    Later(String),
}

/// Where the core's qd-node comes from.
#[async_trait::async_trait]
pub trait NodeGate: Send + Sync {
    /// `GET /internal/machines/qd-node`: the binary the core offers.
    async fn node_binary(&self, identity: &Credentials, ca: &str) -> Result<Vec<u8>, CallError>;
}

/// The running qd-node.
#[derive(Debug, Clone)]
pub struct NodeSelf {
    dir: PathBuf,
    exe: PathBuf,
    sha256: String,
}

impl NodeSelf {
    /// The running one, its records under `agent_dir`/[`DIR`].
    pub fn current(agent_dir: &Path) -> Result<Self, String> {
        let p = std::fs::read_link("/proc/self/exe").map_err(|e| format!("/proc/self/exe: {e}"))?;
        let s = p.to_string_lossy();
        let exe = PathBuf::from(s.strip_suffix(" (deleted)").unwrap_or(&s).to_string());
        let sha256 = sha256_of(Path::new("/proc/self/exe"))?;
        Ok(Self::new(agent_dir, exe, sha256))
    }

    pub fn new(agent_dir: &Path, exe: PathBuf, sha256: String) -> Self {
        Self {
            dir: agent_dir.join(DIR),
            exe,
            sha256,
        }
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// At start: say what runs and a fall back the guard made; whether this
    /// start is a new binary's trial.
    pub fn starting(&self) -> bool {
        tracing::info!(
            version = %version(),
            sha256 = %short(&self.sha256),
            exe = %self.exe.display(),
            "qd-node starts"
        );
        let back = self.file("rolled-back.new");
        if let Some(r) = Record::read(&back) {
            tracing::warn!(
                to = r.get("to_version").unwrap_or("?"),
                to_sha256 = %short(r.get("to_sha256").unwrap_or("")),
                "the core's qd-node did not take over, the previous one runs again: {}",
                reason(&r)
            );
            let _ = std::fs::rename(&back, self.file("rolled-back"));
        }
        let trial = self.file("pending").exists();
        if trial {
            tracing::info!("this qd-node is on trial: it is kept once it reached the core");
        }
        trial
    }

    /// It reached the core: a trial is over; systemd is told it is ready.
    pub fn confirm(&self, trial: bool) {
        if trial {
            if let Some(p) = Record::read(&self.file("pending")) {
                if p.get("to_sha256") == Some(self.sha256.as_str()) {
                    let replaced = Record::default()
                        .with("from_version", p.get("from_version").unwrap_or("?"))
                        .with("from_sha256", p.get("from_sha256").unwrap_or(""))
                        .with("to_version", &version())
                        .with("to_sha256", &self.sha256)
                        .with("at", &now());
                    let _ = write_atomic(&self.file("replaced"), replaced.text().as_bytes(), 0o600);
                    tracing::info!(
                        from = p.get("from_version").unwrap_or("?"),
                        to = %version(),
                        sha256 = %short(&self.sha256),
                        "qd-node replaced itself: the new binary runs"
                    );
                }
            }
            let _ = std::fs::remove_file(self.file("pending"));
        }
        notify_ready();
    }

    /// What its report to the core says of it: version, SHA-256, that it
    /// replaces itself, and the binary the core offered that did not take
    /// over.
    pub fn report(&self) -> serde_json::Value {
        let mut v = json!({
            "version": version(),
            "sha256": self.sha256,
            "self_update": true,
        });
        if let Some(r) = Record::read(&self.file("rolled-back")) {
            v["failed"] = json!({
                "sha256": r.get("to_sha256").unwrap_or(""),
                "version": r.get("to_version").unwrap_or(""),
                "reason": reason(&r),
            });
        }
        v
    }

    /// The core offers the qd-node of SHA-256 `offered`: take it.
    pub async fn step(
        &self,
        offered: &str,
        gate: &dyn NodeGate,
        identity: &Credentials,
        ca: &str,
    ) -> Step {
        if offered == self.sha256 {
            return Step::Keep;
        }
        if Record::read(&self.file("rolled-back"))
            .is_some_and(|r| r.get("to_sha256") == Some(offered))
        {
            return Step::Keep;
        }
        let bytes = match gate.node_binary(identity, ca).await {
            Ok(b) => b,
            Err(e) => return Step::Later(format!("the core's qd-node: {e:?}")),
        };
        match self.put(offered, &bytes).await {
            Ok(()) => Step::Restart,
            Err(why) => {
                tracing::warn!(to_sha256 = %short(offered), "the core's qd-node was not put: {why}");
                let r = Record::default()
                    .with("to_sha256", offered)
                    .with("reason", &why);
                let _ = write_atomic(&self.file("rolled-back"), r.text().as_bytes(), 0o600);
                Step::Keep
            }
        }
    }

    async fn put(&self, offered: &str, bytes: &[u8]) -> Result<(), String> {
        let got = sha256_hex(bytes);
        if got != offered {
            return Err(format!("its SHA-256 is {got}, the core says {offered}"));
        }
        let parent = self.exe.parent().unwrap_or(Path::new("/"));
        let name = self
            .exe
            .file_name()
            .map_or("qd-node".into(), |n| n.to_string_lossy().into_owned());
        let new = parent.join(format!(".{name}.new"));
        write_atomic(&new, bytes, 0o755)?;
        let said = match preflight(&new).await {
            Ok(said) => said,
            Err(e) => {
                let _ = std::fs::remove_file(&new);
                return Err(e);
            }
        };
        let to_version = said.strip_prefix("qd-node ").unwrap_or(&said).to_string();
        let prev = self.file("qd-node.prev");
        let old = std::fs::read(&self.exe).map_err(|e| format!("{}: {e}", self.exe.display()))?;
        write_atomic(&prev, &old, 0o755)?;
        let pending = Record::default()
            .with("bin", &self.exe.to_string_lossy())
            .with("prev", &prev.to_string_lossy())
            .with("from_sha256", &self.sha256)
            .with("from_version", &version())
            .with("to_sha256", offered)
            .with("to_version", &to_version)
            .with("at", &now())
            .with("starts", "0");
        write_atomic(&self.file("pending"), pending.text().as_bytes(), 0o600)?;
        std::fs::rename(&new, &self.exe)
            .map_err(|e| format!("could not put {}: {e}", self.exe.display()))?;
        if let Ok(d) = std::fs::File::open(parent) {
            let _ = d.sync_all();
        }
        tracing::info!(
            from = %version(),
            from_sha256 = %short(&self.sha256),
            to = %to_version,
            to_sha256 = %short(offered),
            "qd-node put the core's qd-node in its place: it restarts into it"
        );
        Ok(())
    }

    /// The guard and the unit's drop-in that runs it, under `systemd_dir`
    /// (`/etc/systemd/system`); `systemctl daemon-reload` when either
    /// changed. Done by a qd-node that is not on trial.
    pub async fn install_unit(&self, systemd_dir: &Path) -> Result<bool, String> {
        let guard = self.file("guard");
        let mut changed = write_if_changed(&guard, GUARD.as_bytes(), 0o700)?;
        let dropin = systemd_dir.join("qd-node.service.d/self-update.conf");
        changed |= write_if_changed(&dropin, drop_in(&guard).as_bytes(), 0o644)?;
        if changed {
            let out = tokio::process::Command::new("systemctl")
                .arg("daemon-reload")
                .output()
                .await
                .map_err(|e| format!("systemctl daemon-reload: {e}"))?;
            if !out.status.success() {
                return Err(format!("systemctl daemon-reload ended {}", out.status));
            }
            tracing::info!(dropin = %dropin.display(), "qd-node's fall back is in its unit");
        }
        Ok(changed)
    }
}

/// The unit's drop-in running `guard`.
pub fn drop_in(guard: &Path) -> String {
    format!(
        "# Written by qd-node (gap 6 of the update tests): it says READY=1 once its\n\
         # start went well; the guard puts the previous qd-node back when a new one\n\
         # does not. 75: it put a new qd-node in its place and is started again.\n\
         [Service]\n\
         Type=notify\n\
         NotifyAccess=main\n\
         TimeoutStartSec=300\n\
         ExecStartPre=-{g} start\n\
         ExecStopPost=-{g} stop\n\
         RestartSec=10\n\
         SuccessExitStatus=75\n\
         RestartForceExitStatus=75\n",
        g = guard.display()
    )
}

fn write_if_changed(path: &Path, bytes: &[u8], mode: u32) -> Result<bool, String> {
    if std::fs::read(path).is_ok_and(|b| b == bytes) {
        return Ok(false);
    }
    write_atomic(path, bytes, mode)?;
    Ok(true)
}

/// `binary version` answers `qd-node …` within [`PREFLIGHT`].
async fn preflight(binary: &Path) -> Result<String, String> {
    let mut tries = 0;
    let out = loop {
        let run = tokio::process::Command::new(binary)
            .arg("version")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output();
        match tokio::time::timeout(PREFLIGHT, run).await {
            // Just written: a child another thread forked meanwhile may
            // still hold it open for writing until it execs (ETXTBSY).
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 20 => {
                tries += 1;
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            other => break other,
        }
    };
    let out = match out {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => return Err(format!("it does not run here: {e}")),
        Err(_) => {
            return Err(format!(
                "it did not answer `version` in {} s",
                PREFLIGHT.as_secs()
            ))
        }
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    let line = stdout.lines().next().unwrap_or_default().trim().to_string();
    if !out.status.success() || !line.starts_with("qd-node ") {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let said = if line.is_empty() {
            stderr.lines().last().unwrap_or_default().trim().to_string()
        } else {
            line
        };
        return Err(format!(
            "it does not run here: `version` ended {} ({said:?})",
            out.status
        ));
    }
    Ok(line)
}

pub fn short(sha: &str) -> &str {
    sha.get(..12).unwrap_or(sha)
}

fn now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    format!("{secs}")
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn sha256_of(path: &Path) -> Result<String, String> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn write_atomic(path: &Path, bytes: &[u8], mode: u32) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    let what = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(what)?;
    }
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp).map_err(what)?;
    f.write_all(bytes).map_err(what)?;
    f.set_permissions(std::fs::Permissions::from_mode(mode))
        .map_err(what)?;
    f.sync_all().map_err(what)?;
    std::fs::rename(&tmp, path).map_err(what)
}

/// `READY=1` to systemd's `NOTIFY_SOCKET`; nothing without one.
pub fn notify_ready() {
    let Some(socket) = std::env::var_os("NOTIFY_SOCKET") else {
        return;
    };
    let sent = (|| -> std::io::Result<()> {
        let s = std::os::unix::net::UnixDatagram::unbound()?;
        let name = socket.to_string_lossy();
        if let Some(abstract_name) = name.strip_prefix('@') {
            use std::os::linux::net::SocketAddrExt;
            let addr = std::os::unix::net::SocketAddr::from_abstract_name(abstract_name)?;
            s.send_to_addr(b"READY=1", &addr)?;
        } else {
            s.send_to(b"READY=1", name.as_ref())?;
        }
        Ok(())
    })();
    if let Err(e) = sent {
        tracing::warn!("could not tell systemd qd-node is ready: {e}");
    }
}

#[cfg(test)]
mod tests;
