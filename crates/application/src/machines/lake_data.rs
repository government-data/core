//! Data buckets in Settings → Lake (quality decision 0114, amendment of
//! 2026-12-22): every bucket the lake has, which of them an administrator
//! marked as holding the entity's data files (a files source's location),
//! each data bucket's lifecycle as the lake has it (read-only: the
//! administrator edits it in the lake's console) and which modules read
//! it. Marking (making the bucket first when asked) and unmarking are
//! audited as `lake:data-bucket:<what>` on `lake/main/data-bucket/<bucket>`;
//! a bucket a module reads is not unmarked. After each change, and at the
//! STS issuer's start and every hour, the lake's adapter is told the data
//! buckets: the STS issuer's ceiling reads them, nothing more.

use auth_gateway::{
    is_internal_bucket, may_be_data_bucket, DataBucket, DataClaim, LayersBucket, Unmarked,
};
use domain::{AdminId, AuditEventType, NewActionAudit, RepositoryError};
use std::sync::Arc;

use crate::lake::{LakeError, LifecycleRule};

use super::{MachinesService, Origin};

/// One bucket as the card shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataBucketView {
    pub bucket: String,
    /// One of the platform's own: never a data bucket.
    pub internal: bool,
    /// Whether the lake has it (a marked bucket deleted in the console
    /// shows as missing).
    pub in_lake: bool,
    /// Its mark, when it is a data bucket.
    pub marked: Option<DataBucket>,
    /// The modules' claims on it (on a bucket not marked: their requests).
    pub claims: Vec<DataClaim>,
    /// Not marked, and a module asks for it: an administrator marks it.
    pub pending: bool,
    /// A data bucket's lifecycle rules (`None`: not read).
    pub lifecycle: Option<Vec<LifecycleRule>>,
    /// Marked for layers (quality decision 0114, layers per bucket).
    pub layers: Option<LayersBucket>,
}

/// The lake's buckets, and why the lake's own list is missing when it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataBucketsView {
    pub buckets: Vec<DataBucketView>,
    pub lake_error: Option<String>,
}

/// Why a data bucket was not marked or unmarked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataBucketError {
    /// No store or no lake adapter here.
    Unavailable,
    /// Not a bucket's name, or an internal bucket.
    NotAllowed,
    /// The lake has no such bucket and it was not asked to make it.
    NotInLake,
    /// Not a data bucket.
    NotMarked,
    /// Modules read it: their claims.
    InUse(Vec<DataClaim>),
    /// Not a bucket that may hold layers (`maint`, `maint-…`).
    LayersNotAllowed,
    /// Its lifecycle expires or moves current objects: the rules, named.
    LayersLifecycle(Vec<String>),
    /// A layers bucket holding tables: its namespaces.
    HasTables(Vec<String>),
    Lake(LakeError),
    Backend(String),
}

impl From<RepositoryError> for DataBucketError {
    fn from(e: RepositoryError) -> Self {
        Self::Backend(e.to_string())
    }
}

impl std::fmt::Display for DataBucketError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable => f.write_str("no data buckets here"),
            Self::NotAllowed => f.write_str("not a bucket that may hold data"),
            Self::NotInLake => f.write_str("the lake has no such bucket"),
            Self::NotMarked => f.write_str("not a data bucket"),
            Self::InUse(c) => write!(f, "read by {} holder(s)", c.len()),
            Self::LayersNotAllowed => f.write_str("not a bucket that may hold layers"),
            Self::LayersLifecycle(r) => {
                write!(f, "lifecycle rules on current objects: {}", r.join(", "))
            }
            Self::HasTables(n) => write!(f, "holds tables in {} namespace(s)", n.len()),
            Self::Lake(e) => write!(f, "the lake: {e}"),
            Self::Backend(e) => write!(f, "{e}"),
        }
    }
}

/// The card's rows: the lake's buckets and the marked ones it lacks, by
/// name; claims and marks by bucket. Pure.
#[must_use]
pub fn bucket_views(
    lake: &[crate::lake::BucketInfo],
    marked: &[DataBucket],
    claims: &[DataClaim],
    layers: &[LayersBucket],
) -> Vec<DataBucketView> {
    let mut names: Vec<&str> = lake.iter().map(|b| b.name.as_str()).collect();
    names.extend(marked.iter().map(|m| m.bucket.as_str()));
    names.extend(claims.iter().map(|c| c.bucket.as_str()));
    names.sort_unstable();
    names.dedup();
    names
        .into_iter()
        .map(|name| {
            let info = lake.iter().find(|b| b.name == name);
            let mark = marked.iter().find(|m| m.bucket == name).cloned();
            let claims: Vec<DataClaim> = claims
                .iter()
                .filter(|c| c.bucket == name)
                .cloned()
                .collect();
            DataBucketView {
                pending: mark.is_none() && !claims.is_empty(),
                bucket: name.to_string(),
                internal: is_internal_bucket(name),
                in_lake: info.is_some(),
                lifecycle: mark.as_ref().and(info.and_then(|i| i.lifecycle.clone())),
                layers: mark
                    .as_ref()
                    .and(layers.iter().find(|l| l.bucket == name).cloned()),
                marked: mark,
                claims,
            }
        })
        .collect()
}

impl MachinesService {
    /// With the data buckets' store.
    pub fn with_data_buckets(mut self, store: Arc<dyn auth_gateway::LakeDataBuckets>) -> Self {
        self.data_buckets = Some(store);
        self
    }

    /// The data buckets' store, for the modules' routes.
    pub fn data_buckets_store(&self) -> Option<Arc<dyn auth_gateway::LakeDataBuckets>> {
        self.data_buckets.clone()
    }

    fn data_store(&self) -> Result<&Arc<dyn auth_gateway::LakeDataBuckets>, DataBucketError> {
        self.data_buckets
            .as_ref()
            .ok_or(DataBucketError::Unavailable)
    }

    pub(super) async fn data_adapter(
        &self,
    ) -> Result<Arc<dyn crate::lake::LakeAdmin>, DataBucketError> {
        let api = self.lake_api.as_ref().ok_or(DataBucketError::Unavailable)?;
        let endpoint = self
            .main_lake_endpoint()
            .await
            .map_err(|e| DataBucketError::Backend(e.to_string()))?;
        let endpoint = endpoint.ok_or(DataBucketError::Lake(LakeError::Unavailable(
            "no main lake machine".into(),
        )))?;
        Ok(api.for_lake(&auth_gateway::Lake::main(), &endpoint))
    }

    /// Every bucket of the lake and the marked ones, for Settings → Lake.
    pub async fn lake_data_buckets(&self) -> Result<DataBucketsView, DataBucketError> {
        let store = self.data_store()?;
        let marked = store.marked().await?;
        let claims = store.claims(None).await?;
        let layers = match &self.layers {
            Some(l) => l.layers().await?,
            None => Vec::new(),
        };
        let lake = match self.data_adapter().await {
            Ok(admin) => admin.buckets().await.map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        let (lake, lake_error) = match lake {
            Ok(b) => (b.buckets, None),
            Err(e) => (Vec::new(), Some(e)),
        };
        Ok(DataBucketsView {
            buckets: bucket_views(&lake, &marked, &claims, &layers),
            lake_error,
        })
    }

    /// Marks `bucket` a data bucket, made in the lake first when `create`
    /// (audited `created`); `true` when it was not marked before.
    pub async fn mark_data_bucket(
        &self,
        bucket: &str,
        create: bool,
        by: &AdminId,
        origin: &Origin,
    ) -> Result<bool, DataBucketError> {
        if !may_be_data_bucket(bucket) {
            return Err(DataBucketError::NotAllowed);
        }
        let store = self.data_store()?;
        let admin = self.data_adapter().await?;
        if create {
            let made = admin
                .make_bucket(bucket)
                .await
                .map_err(DataBucketError::Lake)?;
            if made {
                self.audit_data_bucket(bucket, "created", by, origin)
                    .await?;
                tracing::info!(bucket, "a data bucket made in the lake");
            }
        } else {
            let lake = admin.buckets().await.map_err(DataBucketError::Lake)?;
            if !lake.buckets.iter().any(|b| b.name == bucket) {
                return Err(DataBucketError::NotInLake);
            }
        }
        let new = store.mark(bucket, by, self.clock.now()).await?;
        if new {
            self.audit_data_bucket(bucket, "marked", by, origin).await?;
            tracing::info!(bucket, "a bucket marked as a data bucket");
        }
        self.tell_data_buckets().await;
        Ok(new)
    }

    /// Unmarks `bucket`, unless a module reads it.
    pub async fn unmark_data_bucket(
        &self,
        bucket: &str,
        by: &AdminId,
        origin: &Origin,
    ) -> Result<(), DataBucketError> {
        let store = self.data_store()?;
        let layers = self.refuse_unmark_with_tables(bucket).await?;
        match store.unmark(bucket).await? {
            Unmarked::Unmarked => {}
            Unmarked::NotMarked => return Err(DataBucketError::NotMarked),
            Unmarked::InUse(claims) => return Err(DataBucketError::InUse(claims)),
        }
        self.audit_data_bucket(bucket, "unmarked", by, origin)
            .await?;
        tracing::info!(bucket, "a data bucket unmarked");
        if let Some(access_key) = layers {
            self.forget_layers_user(bucket, &access_key).await;
        }
        self.tell_data_buckets().await;
        Ok(())
    }

    /// Tells the lake's adapter the data buckets now (the STS issuer's
    /// ceiling reads them); a failure is logged, and the next hourly round
    /// tells it again.
    pub async fn tell_data_buckets(&self) {
        if let Err(e) = self.apply_data_buckets().await {
            tracing::warn!(error = %e, "the lake not told the data buckets");
        }
    }

    /// [`Self::tell_data_buckets`], its failure returned.
    pub async fn apply_data_buckets(&self) -> Result<(), DataBucketError> {
        let store = self.data_store()?;
        let buckets: Vec<String> = store
            .marked()
            .await?
            .into_iter()
            .map(|m| m.bucket)
            .filter(|b| may_be_data_bucket(b))
            .collect();
        let layers: Vec<String> = match &self.layers {
            Some(l) => l.layers().await?,
            None => Vec::new(),
        }
        .into_iter()
        .map(|l| l.bucket)
        .filter(|b| buckets.contains(b))
        .collect();
        let admin = self.data_adapter().await?;
        admin
            .set_data_buckets(&buckets, &layers)
            .await
            .map_err(DataBucketError::Lake)?;
        self.reconcile_layers(admin.as_ref(), &layers).await;
        Ok(())
    }

    pub(super) async fn audit_data_bucket(
        &self,
        bucket: &str,
        what: &str,
        by: &AdminId,
        origin: &Origin,
    ) -> Result<(), DataBucketError> {
        let event = NewActionAudit {
            event_type: AuditEventType::ResourceChanged,
            admin_id: Some(by.clone()),
            service_account: None,
            job_id: None,
            action: format!("lake:data-bucket:{what}"),
            resource: format!("lake/main/data-bucket/{bucket}"),
            ip: origin.ip.clone(),
            user_agent: origin.user_agent.clone(),
            occurred_at: self.clock.now(),
        };
        self.record(event).await.map_err(DataBucketError::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lake::BucketInfo;
    use std::time::SystemTime;

    fn info(name: &str, lifecycle: Option<Vec<LifecycleRule>>) -> BucketInfo {
        BucketInfo {
            name: name.into(),
            created_at: None,
            lifecycle,
        }
    }

    #[test]
    fn the_card_lists_the_lakes_buckets_and_the_marked_ones_it_lost() {
        let rule = LifecycleRule {
            expire_days: Some(30),
            enabled: true,
            ..LifecycleRule::default()
        };
        let lake = [
            info("qd-lake", None),
            info("files", Some(vec![rule.clone()])),
            info("other", Some(vec![rule])),
        ];
        let mark = |b: &str| DataBucket {
            bucket: b.into(),
            marked_by: "a".into(),
            marked_at: SystemTime::UNIX_EPOCH,
        };
        let claim = DataClaim {
            module: "quality".into(),
            holder: "source/s".into(),
            bucket: "files".into(),
            prefix: "x/".into(),
            claimed_at: SystemTime::UNIX_EPOCH,
        };
        let asked = DataClaim {
            bucket: "wanted".into(),
            holder: "source/w".into(),
            ..claim.clone()
        };
        let views = bucket_views(&lake, &[mark("files"), mark("gone")], &[claim, asked], &[]);
        let names: Vec<&str> = views.iter().map(|v| v.bucket.as_str()).collect();
        assert_eq!(names, ["files", "gone", "other", "qd-lake", "wanted"]);
        // A bucket a module asks for and nobody marked: pending.
        assert!(views[4].pending && !views[4].in_lake && views[4].marked.is_none());
        assert!(!views[0].pending);
        assert!(views[3].internal && views[3].marked.is_none());
        assert_eq!(views[0].claims.len(), 1);
        assert!(views[0].lifecycle.is_some());
        // An unmarked bucket's lifecycle is not shown; a lost one is missing.
        assert!(views[2].lifecycle.is_none());
        assert!(!views[1].in_lake && views[1].marked.is_some());
    }
}
