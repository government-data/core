//! A files source's events (quality decision 0114, amendment of
//! 2026-12-24): the lake tells a module, as soon as an object lands or is
//! deleted under a prefix it reads, by a webhook of its own.
//!
//! - `PUT /file-events/target` with [`EventsTarget`]: the lake's one
//!   webhook target, [`TARGET`], made or made again (RustFS's admin API,
//!   no restart): it posts to `endpoint` with the lake machine's
//!   certificate and `Authorization: Bearer <token>`, and keeps what it
//!   could not deliver in a queue on the lake's data disk. Answers
//!   [`EventsTargetState`].
//! - `DELETE /file-events/target`: every bucket's rules naming it taken
//!   off first (RustFS refuses to delete a target a rule names), then it.
//! - `PUT /file-events/buckets/{bucket}` with [`BucketEvents`]: the
//!   bucket's rules of `owner` become one per prefix (objects created and
//!   removed), the bucket's other rules kept; no prefix takes them off.
//!   Never an internal bucket. Answers [`BucketEvents`] as applied.

use serde::{Deserialize, Serialize};

use super::BASE;

/// The webhook target's name in the lake (its ARN
/// `arn:rustfs:sqs::qdfiles:webhook`).
pub const TARGET: &str = "qdfiles";

/// The prefix of the rules' ids the adapter writes: `qd-<owner>-<n>`.
pub const RULE_PREFIX: &str = "qd-";

/// `PUT` with [`EventsTarget`]: [`EventsTargetState`]; `DELETE`: `204`.
pub fn file_events_target_path() -> String {
    format!("{BASE}/file-events/target")
}

/// `PUT` with [`BucketEvents`]: [`BucketEvents`].
pub fn file_events_bucket_path(bucket: &str) -> String {
    format!("{BASE}/file-events/buckets/{bucket}")
}

/// Where the lake posts its events, and the token it sends.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventsTarget {
    /// `https://<the master's internal name>/modules/<module>/…`.
    pub endpoint: String,
    /// Sent as `Authorization: Bearer <token>`; never logged.
    pub token: String,
}

impl std::fmt::Debug for EventsTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventsTarget")
            .field("endpoint", &self.endpoint)
            .finish_non_exhaustive()
    }
}

/// The target as the lake lists it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventsTargetState {
    /// The ARN a bucket's rule names.
    pub arn: String,
    /// `online`, `offline` or what the lake says (empty: not listed yet).
    #[serde(default)]
    pub status: String,
}

/// One owner's rules on a bucket: a rule per prefix.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BucketEvents {
    /// Who the rules are for (a module's name): letters, digits and `-`.
    pub owner: String,
    /// Folders, each ending in `/`; empty: the whole bucket. None: the
    /// owner's rules taken off.
    #[serde(default)]
    pub prefixes: Vec<String>,
}

/// Whether `owner` may name rules: 1 to 40 of `a-z`, `0-9`, `-`.
pub fn valid_owner(owner: &str) -> bool {
    (1..=40).contains(&owner.len())
        && owner
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_never_shows() {
        let t = EventsTarget {
            endpoint: "https://m.example/modules/quality/x".into(),
            token: "the-token".into(),
        };
        let shown = format!("{t:?}");
        assert!(!shown.contains("the-token"), "{shown}");
        assert!(shown.contains("modules/quality"));
    }

    #[test]
    fn owners_and_paths() {
        assert!(valid_owner("quality"));
        assert!(!valid_owner("Quality"));
        assert!(!valid_owner(""));
        assert!(!valid_owner("a/b"));
        assert_eq!(
            file_events_bucket_path("files"),
            "/lake-admin/v1/file-events/buckets/files"
        );
    }
}
