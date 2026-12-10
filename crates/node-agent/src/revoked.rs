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

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// The file, in the agent's directory and in each module's copy.
pub const FILE: &str = "revoked-serials";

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
    let file = dir.join(FILE);
    let body = text(&normal(serials));
    if std::fs::read(&file).is_ok_and(|b| b == body.as_bytes()) {
        return Ok(false);
    }
    let tmp = dir.join(format!(".{FILE}.tmp"));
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
}
