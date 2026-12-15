//! A renewal asked by a person on the master (`qd renew`, 2026-12-11).
//! The core's answer to the node agent's ask every minute (a joined
//! machine's `role-state`, the master's node's `revoked`) carries
//! `"renew": "<unix seconds>"` while one is asked and not done; the agent
//! keeps that value in `<QD_AGENT_DIR>/renew-requested`, and the
//! certificate's loop ([`crate::agent`]) renews at once when it holds a
//! value it has not served yet. Once renewed it writes the value into
//! `renew-done`, so an answer read just before the renewal does not ask
//! for a second one (a second renewal within the grace would drop the
//! certificate the machine's services may still present).

use std::path::Path;

/// The value asked, in the agent's directory.
pub const FILE: &str = "renew-requested";
/// The last value served.
pub const DONE_FILE: &str = "renew-done";

/// Whether `value` is one the core hands: Unix seconds.
fn valid(value: &str) -> bool {
    !value.is_empty() && value.len() <= 20 && value.bytes().all(|b| b.is_ascii_digit())
}

fn read(dir: &Path, name: &str) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(name)).ok()?;
    let text = text.trim();
    valid(text).then(|| text.to_string())
}

/// Keep the core's answer: a value asked written (unless served already),
/// none asked removes the file. A failure is logged: asked again in a
/// minute.
pub fn keep(dir: &Path, asked: Option<&str>) {
    let file = dir.join(FILE);
    match asked.filter(|v| valid(v)) {
        Some(value) => {
            if read(dir, DONE_FILE).as_deref() == Some(value)
                || read(dir, FILE).as_deref() == Some(value)
            {
                return;
            }
            match put(dir, FILE, value) {
                Ok(()) => tracing::info!("a renewal of the certificate was asked: renewing now"),
                Err(e) => tracing::warn!("the renewal asked: {}: {e}", file.display()),
            }
        }
        None => {
            if let Err(e) = std::fs::remove_file(&file) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!("the renewal asked: {}: {e}", file.display());
                }
            }
        }
    }
}

/// The value asked and not served yet.
pub fn pending(dir: &Path) -> Option<String> {
    let asked = read(dir, FILE)?;
    (read(dir, DONE_FILE).as_deref() != Some(asked.as_str())).then_some(asked)
}

/// `value` served: kept as done, the request removed.
pub fn served(dir: &Path, value: &str) {
    if let Err(e) = put(dir, DONE_FILE, value) {
        tracing::warn!("the renewal asked, served: {e}");
    }
    if read(dir, FILE).as_deref() == Some(value) {
        let _ = std::fs::remove_file(dir.join(FILE));
    }
}

/// `dir/name` with `value`, written aside and renamed.
fn put(dir: &Path, name: &str, value: &str) -> std::io::Result<()> {
    let tmp = dir.join(format!(".{name}.tmp"));
    std::fs::write(&tmp, format!("{value}\n"))?;
    std::fs::rename(&tmp, dir.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(std::path::PathBuf);

    impl Dir {
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn dir() -> Dir {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("qd-renew-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }

    #[test]
    fn a_value_asked_is_pending_until_served() {
        let d = dir();
        assert_eq!(pending(d.path()), None);
        keep(d.path(), Some("1765440000"));
        assert_eq!(pending(d.path()).as_deref(), Some("1765440000"));
        served(d.path(), "1765440000");
        assert_eq!(pending(d.path()), None);
        assert!(!d.path().join(FILE).exists());
    }

    #[test]
    fn an_answer_read_before_the_renewal_does_not_ask_again() {
        let d = dir();
        keep(d.path(), Some("100"));
        served(d.path(), "100");
        keep(d.path(), Some("100"));
        assert_eq!(pending(d.path()), None);
        // A new request is another value.
        keep(d.path(), Some("200"));
        assert_eq!(pending(d.path()).as_deref(), Some("200"));
    }

    #[test]
    fn none_asked_removes_it_and_nonsense_is_ignored() {
        let d = dir();
        keep(d.path(), Some("100"));
        keep(d.path(), None);
        assert_eq!(pending(d.path()), None);
        keep(d.path(), Some("../x"));
        assert_eq!(pending(d.path()), None);
    }
}
