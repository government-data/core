//! Data buckets (quality decision 0114, amendment of 2026-12-22): buckets
//! of the platform's lake an administrator marks as holding the entity's
//! data files, which a module may then read (a files source's location).
//! Internal buckets never are: the warehouse and every `qd-…` bucket
//! (modules' stores, the backups, Loki's and Mimir's). A module claims a
//! bucket and a prefix for one of its holders (quality: `source/<name>`)
//! before it asks keys to read there; a bucket with claims is not
//! unmarked. Pure rules here; the store is a port.

use std::time::SystemTime;

use ::domain::{AdminId, RepositoryError};

/// Every bucket whose name starts so is the platform's own.
pub const INTERNAL_PREFIX: &str = "qd-";

/// The longest prefix a claim names (bytes).
pub const MAX_PREFIX: usize = 512;

/// Whether `bucket` is one of the platform's own: never a data bucket.
#[must_use]
pub fn is_internal_bucket(bucket: &str) -> bool {
    bucket.starts_with(INTERNAL_PREFIX) || bucket == crate::domain::LAKE_NAME
}

/// Whether `bucket` may be marked: a bucket's name as the lake's grants
/// take it (3 to 63 of `a-z`, `0-9`, `-`, not starting or ending in `-`)
/// and not an internal one.
#[must_use]
pub fn may_be_data_bucket(bucket: &str) -> bool {
    let b = bucket.as_bytes();
    (3..=63).contains(&b.len())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
        && b[0] != b'-'
        && b[b.len() - 1] != b'-'
        && !is_internal_bucket(bucket)
}

/// Whether `prefix` is a prefix a claim or a read may name: empty (the
/// whole bucket), or parts of `[A-Za-z0-9._-]` (never `.` nor `..`, none
/// empty) each followed by `/`; at most [`MAX_PREFIX`] bytes.
#[must_use]
pub fn valid_prefix(prefix: &str) -> bool {
    if prefix.is_empty() {
        return true;
    }
    let Some(inner) = prefix.strip_suffix('/') else {
        return false;
    };
    prefix.len() <= MAX_PREFIX
        && inner.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
}

/// Whether a read under `asked` is covered by a claim on `claimed`: the
/// claim's prefix is the asked one or one of its folders.
#[must_use]
pub fn covers(claimed: &str, asked: &str) -> bool {
    valid_prefix(claimed) && valid_prefix(asked) && asked.starts_with(claimed)
}

/// A data bucket as marked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataBucket {
    pub bucket: String,
    pub marked_by: String,
    pub marked_at: SystemTime,
}

/// A module's claim on a data bucket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataClaim {
    pub module: String,
    pub holder: String,
    pub bucket: String,
    pub prefix: String,
    pub claimed_at: SystemTime,
}

/// What unmarking a bucket did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unmarked {
    Unmarked,
    /// It was not marked.
    NotMarked,
    /// Modules read it: their claims, nothing changed.
    InUse(Vec<DataClaim>),
}

/// What a claim did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Claimed {
    Claimed,
    /// The bucket is not a data bucket yet: the claim is kept as the
    /// module asking for it (pending in Settings → Lake), and reads nothing.
    NotMarked,
}

/// Port: the data buckets and their claims.
#[async_trait::async_trait]
pub trait LakeDataBuckets: Send + Sync {
    /// Every data bucket, by name.
    async fn marked(&self) -> Result<Vec<DataBucket>, RepositoryError>;

    /// Marks `bucket`; `false` when it was marked already.
    async fn mark(
        &self,
        bucket: &str,
        by: &AdminId,
        at: SystemTime,
    ) -> Result<bool, RepositoryError>;

    /// Unmarks `bucket` unless a module claims it (in one transaction).
    async fn unmark(&self, bucket: &str) -> Result<Unmarked, RepositoryError>;

    /// Every claim, or `bucket`'s.
    async fn claims(&self, bucket: Option<&str>) -> Result<Vec<DataClaim>, RepositoryError>;

    /// `module`'s claim for `holder`: `bucket` under `prefix`, replacing the
    /// holder's earlier one; kept on a bucket not marked yet (a request).
    async fn claim(
        &self,
        module: &str,
        holder: &str,
        bucket: &str,
        prefix: &str,
        at: SystemTime,
    ) -> Result<Claimed, RepositoryError>;

    /// Releases `module`'s claim for `holder`; `false` when it had none.
    async fn release(&self, module: &str, holder: &str) -> Result<bool, RepositoryError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn internal_buckets_are_never_data_buckets() {
        for internal in [
            "qd-lake",
            "qd-store-core-backups",
            "qd-store-observability-logs",
            "qd-anything",
        ] {
            assert!(is_internal_bucket(internal), "{internal}");
            assert!(!may_be_data_bucket(internal), "{internal}");
        }
        for data in ["files", "entregas-2026", "abc"] {
            assert!(may_be_data_bucket(data), "{data}");
        }
        for bad in [
            "ab",
            "Files",
            "-files",
            "files-",
            "a.b.c",
            "a_b",
            &"x".repeat(64),
        ] {
            assert!(!may_be_data_bucket(bad), "{bad}");
        }
    }

    #[test]
    fn prefixes_are_folders_never_ways_out() {
        for ok in ["", "a/", "ventas/2026/", "A-b_c.d/"] {
            assert!(valid_prefix(ok), "{ok:?}");
        }
        for bad in ["a", "/a/", "a//", "../", "a/../", "./", "a b/", "a*/", "ñ/"] {
            assert!(!valid_prefix(bad), "{bad:?}");
        }
        assert!(covers("", "x/"));
        assert!(covers("ventas/", "ventas/"));
        assert!(covers("ventas/", "ventas/diario/"));
        assert!(!covers("ventas/", "ventasx/"));
        assert!(!covers("ventas/diario/", "ventas/"));
    }

    proptest! {
        /// A covered prefix is always under its claim, part by part: the
        /// claim's folders are the asked one's first folders.
        #[test]
        fn a_covered_read_stays_under_its_claim(
            claim in prop::collection::vec("[a-z0-9._-]{1,6}", 0..3),
            asked in prop::collection::vec("[a-z0-9._-]{1,6}", 0..4),
        ) {
            let join = |p: &[String]| p.iter().map(|s| format!("{s}/")).collect::<String>();
            let (c, a) = (join(&claim), join(&asked));
            if covers(&c, &a) {
                let parts: Vec<&str> = a.trim_end_matches('/').split('/').collect();
                let cparts: Vec<&str> = c.trim_end_matches('/').split('/').filter(|p| !p.is_empty()).collect();
                prop_assert!(cparts.len() <= parts.len());
                prop_assert_eq!(&parts[..cparts.len()], &cparts[..]);
            }
        }
    }
}
