//! The revoked certificates' list (sdk decision 0034, amendment of
//! 2026-12-10): the serials the core's `role-state` answer names, kept in
//! `<QD_AGENT_DIR>/revoked-serials` and copied with the machine's
//! certificate into every module's copy ([`crate::machine_copies`]), for
//! what checks certificates without the core: the lake's gate lets the
//! backups bucket through on a client certificate alone, and asks its
//! adapter whether that certificate's serial is listed.
//!
//! The file: a comment line, then one serial per line, lowercase hex of
//! whole bytes with no leading zero byte (as the core keeps them), sorted.
//! Written aside and renamed, only when it changes. Empty of serials when
//! none is revoked: its presence says the list is the core's.
//!
//! Beside it, `revoked-before` (sdk decision 0034, third amendment of
//! 2026-12-10): the machines signed again on the spot (a restored master's
//! machine and agent), each with the moment its earlier certificates are
//! revoked before. A comment line, then `<role> <machine> <unix seconds>`
//! per line, sorted: a client certificate `O=qd, OU=<role>,
//! CN=<machine>` whose notBefore is earlier is refused, also one the core
//! never recorded (a renewal between the copy a master was restored from
//! and its loss). Written the same way, from a core that says them.
//!
//! On a joined machine the role's `role-state` answer carries both; the
//! master's node, which follows no role, asks `GET
//! /internal/machines/revoked` every minute ([`refresh`]), and the update
//! agent copies them into the master's modules.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// The file, in the agent's directory and in each module's copy.
pub const FILE: &str = "revoked-serials";
/// The machines' revoked moments, beside it.
pub const BEFORE_FILE: &str = "revoked-before";

/// A machine whose certificates that start before `before` (Unix seconds)
/// are revoked.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
pub struct Before {
    pub role: String,
    pub machine: String,
    pub before: u64,
}

/// Whether `text` is a label as the core's roles and machine names are.
fn label(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 63
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The moments as the file keeps them: sorted, once each, anything that is
/// not a role and a name left out.
pub fn normal_before(all: &[Before]) -> Vec<Before> {
    let mut out: Vec<Before> = all
        .iter()
        .filter(|b| label(&b.role) && label(&b.machine))
        .cloned()
        .collect();
    out.sort();
    out.dedup();
    out
}

/// `revoked-before`'s text for `all` (already [`normal_before`]).
pub fn before_text(all: &[Before]) -> String {
    let mut t = String::from(
        "# Machines whose certificates starting earlier are revoked (qd-node, from the core): role machine unix-seconds\n",
    );
    for b in all {
        t.push_str(&format!("{} {} {}\n", b.role, b.machine, b.before));
    }
    t
}

/// `dir/revoked-before` with `all`, as [`write`] does.
pub fn write_before(dir: &Path, all: &[Before]) -> Result<bool, String> {
    put(dir, BEFORE_FILE, &before_text(&normal_before(all)))
}

/// Both lists written from a core's answer, each logged when it changed.
pub fn keep(dir: &Path, serials: Option<&[String]>, before: Option<&[Before]>) {
    if let Some(serials) = serials {
        match write(dir, serials) {
            Ok(true) => tracing::info!(
                revoked = serials.len(),
                "the revoked certificates' list changed"
            ),
            Ok(false) => {}
            Err(e) => tracing::warn!("the revoked certificates' list: {e}"),
        }
    }
    if let Some(before) = before {
        match write_before(dir, before) {
            Ok(true) => tracing::info!(
                machines = before.len(),
                "the machines' revoked moments changed"
            ),
            Ok(false) => {}
            Err(e) => tracing::warn!("the machines' revoked moments: {e}"),
        }
    }
}

/// `GET /internal/machines/revoked`'s answer: `(serials, before)`; `None`
/// when it is not one.
pub fn from_answer(body: &[u8]) -> Option<(Vec<String>, Vec<Before>)> {
    #[derive(serde::Deserialize)]
    struct Answer {
        revoked: Vec<String>,
        #[serde(default)]
        revoked_before: Vec<Before>,
    }
    let a: Answer = serde_json::from_slice(body).ok()?;
    Some((normal(&a.revoked), normal_before(&a.revoked_before)))
}

/// The renewal asked of the machine in the same answer
/// ([`crate::renew_request`]).
pub fn renew_from_answer(body: &[u8]) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Answer {
        #[serde(default)]
        renew: Option<String>,
    }
    serde_json::from_slice::<Answer>(body).ok()?.renew
}

/// The master's node (no role to follow): both lists asked of the core and
/// kept, every minute, for as long as it runs; a failed ask keeps what was
/// there.
pub async fn refresh(store: crate::store::FileStore, api: crate::http::HttpApi) {
    loop {
        match crate::restart::identity(&store) {
            Ok((identity, ca)) => match api.revocations(&identity, &ca).await {
                Ok((serials, before, renew)) => {
                    crate::renew_request::keep(store.dir(), renew.as_deref());
                    keep(store.dir(), Some(&serials), Some(&before))
                }
                Err(e) => tracing::debug!("the revoked certificates, asked again later: {e:?}"),
            },
            Err(e) => tracing::debug!("the revoked certificates, once there is a certificate: {e}"),
        }
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
}

/// The serials as the file keeps them: normalised, sorted, once each;
/// anything that is not hex left out.
pub fn normal(serials: &[String]) -> Vec<String> {
    let mut out: Vec<String> = serials.iter().filter_map(|s| serial(s)).collect();
    out.sort();
    out.dedup();
    out
}

/// One serial normalised: lowercase hex of whole bytes, no leading zero
/// byte; `None` if it is not hex.
pub fn serial(text: &str) -> Option<String> {
    let digits: String = text
        .trim()
        .chars()
        .filter(|c| *c != ':')
        .collect::<String>()
        .to_ascii_lowercase();
    if digits.is_empty() || digits.len() > 128 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let padded = if digits.len() % 2 == 1 {
        format!("0{digits}")
    } else {
        digits
    };
    let mut s = padded.as_str();
    while s.len() > 2 && s.starts_with("00") {
        s = &s[2..];
    }
    (s != "00").then(|| s.to_string())
}

/// The file's text for `serials` (already [`normal`]).
pub fn text(serials: &[String]) -> String {
    let mut t =
        String::from("# Revoked certificates of the installation's CA (qd-node, from the core)\n");
    for s in serials {
        t.push_str(s);
        t.push('\n');
    }
    t
}

/// `dir/revoked-serials` with `serials`, mode `0644`, unless it already
/// says them: whether it was written.
pub fn write(dir: &Path, serials: &[String]) -> Result<bool, String> {
    put(dir, FILE, &text(&normal(serials)))
}

/// `dir/name` with `body`, mode `0644`, unless it already says it.
fn put(dir: &Path, name: &str, body: &str) -> Result<bool, String> {
    let file = dir.join(name);
    if std::fs::read(&file).is_ok_and(|b| b == body.as_bytes()) {
        return Ok(false);
    }
    let tmp = dir.join(format!(".{name}.tmp"));
    let _ = std::fs::remove_file(&tmp);
    let what = |e: std::io::Error| format!("{}: {e}", file.display());
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(&tmp)
        .map_err(what)?;
    let done = f
        .write_all(body.as_bytes())
        .and_then(|()| f.sync_all())
        .and_then(|()| std::fs::rename(&tmp, &file));
    if let Err(e) = done {
        let _ = std::fs::remove_file(&tmp);
        return Err(what(e));
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serials_are_normalised_sorted_and_once() {
        let given = ["AB:CD", "00ff", "abcd", "xyz", "0abc"].map(String::from);
        assert_eq!(normal(&given), ["0abc", "abcd", "ff"]);
        assert_eq!(serial("00"), None);
    }

    #[test]
    fn the_file_is_written_only_when_it_changes() {
        let dir = std::env::temp_dir().join(format!("qd-revoked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(write(&dir, &["ab".into()]).unwrap());
        assert!(!write(&dir, &["AB".into()]).unwrap());
        let body = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(body.starts_with('#') && body.ends_with("ab\n"), "{body}");
        assert!(write(&dir, &[]).unwrap());
        let body = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert_eq!(body.lines().filter(|l| !l.starts_with('#')).count(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_machines_moments_are_kept_sorted_and_only_labels() {
        let dir = std::env::temp_dir().join(format!("qd-revoked-before-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let b = |role: &str, machine: &str, before| Before {
            role: role.into(),
            machine: machine.into(),
            before,
        };
        let given = [
            b("updater", "updater", 20),
            b("app", "qd-master", 10),
            b("app", "bad name", 1),
        ];
        assert!(write_before(&dir, &given).unwrap());
        assert!(!write_before(&dir, &given[..2]).unwrap(), "the same list");
        let body = std::fs::read_to_string(dir.join(BEFORE_FILE)).unwrap();
        let lines: Vec<&str> = body.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(lines, ["app qd-master 10", "updater updater 20"]);
        let answer = br#"{"revoked":["AB:CD"],"revoked_before":[{"role":"app","machine":"qd-master","before":10}]}"#;
        let (serials, before) = from_answer(answer).unwrap();
        assert_eq!(serials, ["abcd"]);
        assert_eq!(before, [b("app", "qd-master", 10)]);
        assert!(from_answer(b"{}").is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
