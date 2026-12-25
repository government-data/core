//! The machine's clock in its role-state report (2026-12-24, after lake-1's
//! clock fell ~70 s behind: RustFS wrote an Iceberg table's metadata with
//! its own time, Trino's snapshot carried the master's, and Iceberg refuses
//! metadata updated more than a minute before its last snapshot, so the
//! table could not be read again). The report carries what the machine's
//! clock says when it is sent and whether its time service says it is
//! synchronised; the core compares that with its own clock (the master's)
//! when the report arrives: `qd doctor`'s `clock` line and Grafana's
//! `clock_skew` alerts. The kernel's own offset (`node_timex_offset_seconds`)
//! is the time service's residual correction, small even then.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

/// How long `timedatectl` may take.
const ASK_FOR: Duration = Duration::from_secs(5);

/// `timedatectl show --property=NTPSynchronized --value`'s answer: `yes` or
/// `no`; anything else is not known.
pub fn synchronized_from(output: &str) -> Option<bool> {
    match output.trim() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

/// Whether the machine's time service says its clock is synchronised;
/// `None` without `timedatectl` (no systemd) or when it does not answer.
pub async fn synchronized() -> Option<bool> {
    let mut command = tokio::process::Command::new("timedatectl");
    command
        .args(["show", "--property=NTPSynchronized", "--value"])
        .kill_on_drop(true);
    let out = tokio::time::timeout(ASK_FOR, command.output())
        .await
        .ok()?
        .ok()?;
    out.status
        .success()
        .then(|| synchronized_from(&String::from_utf8_lossy(&out.stdout)))
        .flatten()
}

/// The report's `clock`: `{"unix_ms", "synchronized"?}`, `unix_ms` the
/// machine's clock at `now`.
pub fn report(now: SystemTime, synchronized: Option<bool>) -> Value {
    let unix_ms = now
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0);
    let mut v = json!({ "unix_ms": unix_ms });
    if let Some(s) = synchronized {
        v["synchronized"] = json!(s);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timedatectl_says_yes_or_no_and_nothing_else_is_known() {
        assert_eq!(synchronized_from("yes\n"), Some(true));
        assert_eq!(synchronized_from("no"), Some(false));
        assert_eq!(synchronized_from(""), None);
        assert_eq!(synchronized_from("maybe"), None);
    }

    #[test]
    fn the_clock_is_sent_in_milliseconds_with_its_service_state_when_known() {
        let at = UNIX_EPOCH + Duration::from_millis(1_798_157_530_535);
        assert_eq!(
            report(at, Some(false)),
            json!({ "unix_ms": 1_798_157_530_535_i64, "synchronized": false })
        );
        assert_eq!(
            report(at, None),
            json!({ "unix_ms": 1_798_157_530_535_i64 })
        );
    }
}
