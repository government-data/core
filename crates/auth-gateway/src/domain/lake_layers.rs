//! Layers buckets (quality decision 0114, amendment of 2026-12-22, later):
//! a data bucket an administrator marks for layers holds a dataset's whole
//! layered architecture (bronze, silver, its gold rows) as Iceberg tables
//! of its own, besides the files it may hold. Each has its own query-engine
//! key (never shared between buckets) whose revision grows each time it is
//! made, so the quality module installs its catalogs again. A layers bucket
//! holding tables is never unmarked. Pure rules here; the store is a port.

use std::time::SystemTime;

use ::domain::{AdminId, RepositoryError};

use super::{may_be_data_bucket, LakeRootKeys};

/// Whether `bucket` may be marked for layers: a data bucket whose name
/// does not take a layer catalog's own (`lake_maint_<s>` would be both
/// the maintenance catalog of `<s>` and the jobs' catalog of `maint-<s>`).
#[must_use]
pub fn may_hold_layers(bucket: &str) -> bool {
    may_be_data_bucket(bucket) && bucket != "maint" && !bucket.starts_with("maint-")
}

/// A layers bucket's three Trino catalogs, named after it (`-` → `_`):
/// `lake_<s>`, `lake_maint_<s>`, `gold_<s>`. The platform's own `qd-lake`
/// is a layers bucket like any other: `lake_qd_lake`, `lake_maint_qd_lake`,
/// `gold_qd_lake` (core decision 0112, amendment of 2026-12-23: no bucket
/// goes unnamed).
#[must_use]
pub fn layer_catalogs(bucket: &str) -> [String; 3] {
    let s = bucket.replace('-', "_");
    [
        format!("lake_{s}"),
        format!("lake_maint_{s}"),
        format!("gold_{s}"),
    ]
}

/// A layers bucket as marked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayersBucket {
    pub bucket: String,
    /// Its query-engine key's revision (from 1).
    pub revision: i64,
    pub by: String,
    pub at: SystemTime,
}

/// What marking a bucket for layers did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayersMarked {
    /// Marked now, its key made.
    Marked,
    /// It was marked already.
    Already,
    /// Not a data bucket.
    NotMarked,
}

/// Port: the layers buckets and their query-engine keys (sealed at rest).
#[async_trait::async_trait]
pub trait LakeLayersStore: Send + Sync {
    /// Every layers bucket, by name.
    async fn layers(&self) -> Result<Vec<LayersBucket>, RepositoryError>;

    /// Marks the data bucket `bucket` for layers, its query-engine key made
    /// now from the system's randomness (revision 1).
    async fn mark(
        &self,
        bucket: &str,
        by: &AdminId,
        at: SystemTime,
    ) -> Result<LayersMarked, RepositoryError>;

    /// `bucket`'s query-engine key and its revision; `None` when it is not
    /// a layers bucket.
    async fn keys(&self, bucket: &str) -> Result<Option<(LakeRootKeys, i64)>, RepositoryError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn a_layers_bucket_is_a_data_bucket_whose_catalogs_name_no_other() {
        assert!(may_hold_layers("datos-a"));
        assert!(may_hold_layers("maintenance"));
        for not in ["maint", "maint-a", "qd-lake", "qd-store-x", "Datos", "a"] {
            assert!(!may_hold_layers(not), "{not}");
        }
    }

    #[test]
    fn qd_lake_s_catalogs_are_named_after_it() {
        assert_eq!(
            layer_catalogs("qd-lake"),
            ["lake_qd_lake", "lake_maint_qd_lake", "gold_qd_lake"]
        );
    }

    proptest! {
        /// Two layers buckets never share a catalog name (`-` → `_`,
        /// prefixed `lake_`, `lake_maint_`, `gold_`).
        #[test]
        fn no_two_layers_buckets_share_a_catalog(a in "[a-z0-9][a-z0-9-]{1,10}[a-z0-9]", b in "[a-z0-9][a-z0-9-]{1,10}[a-z0-9]") {
            prop_assume!(a != b && may_hold_layers(&a) && may_hold_layers(&b));
            let (ca, cb) = (layer_catalogs(&a), layer_catalogs(&b));
            for x in &cb {
                prop_assert!(!layer_catalogs("qd-lake").contains(x), "{} takes qd-lake's {}", b, x);
            }
            for x in &ca {
                prop_assert!(!cb.contains(x), "{} {} share {}", a, b, x);
            }
        }
    }
}
