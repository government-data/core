//! Layers buckets in Settings → Lake (quality decision 0114, amendment of
//! 2026-12-22, later: layers per bucket). An administrator marks a data
//! bucket for layers: the quality module may then put a dataset's whole
//! layered architecture there (bronze, silver, the files' rejects, its gold
//! rows) as tables of the bucket's own table catalog, read and written by
//! the query engine with the bucket's own key, never another bucket's.
//!
//! - Marking is refused while the bucket's lifecycle expires or moves
//!   current objects (`LayersLifecycle`, the rules named): such a rule would
//!   delete a table's files under it. RustFS (1.0.7) ignores lifecycle on a
//!   table bucket's tables anyway; the rule is refused so nobody counts on
//!   it.
//! - At each hourly round the lake is told again (table bucket, versioning,
//!   the engine's user): a rule on current objects added since in the
//!   lake's console is taken off and audited `lake:data-bucket:
//!   lifecycle-stripped` (the console cannot be refused, so the round
//!   strips rather than refuses).
//! - A layers bucket holding tables (any namespace in its table catalog) is
//!   never unmarked (`HasTables`); unmarked when empty, its engine's user
//!   is removed.
//! - The modules' routes list the layers buckets with each key's revision
//!   and give the quality module a bucket's key (`/v1/lake/layers`).

use auth_gateway::{may_hold_layers, LayersBucket, LayersMarked};
use domain::{AdminId, AuditEventType, NewActionAudit};
use std::sync::Arc;

use crate::lake::{LakeAdmin, LakeError, LakeKeys};
use crate::notifications::LayersStep;

use super::{DataBucketError, MachinesService, Origin};

/// The lifecycle rules that keep `bucket` from being marked for layers,
/// from the lake's list (`None`: the lake did not say its lifecycle, so it
/// cannot be told safe). Pure.
pub(super) fn refusing_rules(
    lake: &[crate::lake::BucketInfo],
    bucket: &str,
) -> Option<Vec<String>> {
    let info = lake.iter().find(|b| b.name == bucket)?;
    info.lifecycle
        .as_deref()
        .map(contracts::lake_admin::current_rules)
}

impl MachinesService {
    /// With the layers buckets' store.
    pub fn with_layers(mut self, store: Arc<dyn auth_gateway::LakeLayersStore>) -> Self {
        self.layers = Some(store);
        self
    }

    fn layers_store(&self) -> Result<&Arc<dyn auth_gateway::LakeLayersStore>, DataBucketError> {
        self.layers.as_ref().ok_or(DataBucketError::Unavailable)
    }

    /// Marks the data bucket `bucket` for layers and tells the lake; `true`
    /// when it was not marked before (marked again, the lake is told
    /// again).
    pub async fn mark_layers_bucket(
        &self,
        bucket: &str,
        by: &AdminId,
        origin: &Origin,
    ) -> Result<bool, DataBucketError> {
        if !may_hold_layers(bucket) {
            return Err(DataBucketError::LayersNotAllowed);
        }
        let store = self.layers_store()?;
        let data = self
            .data_buckets
            .as_ref()
            .ok_or(DataBucketError::Unavailable)?;
        if !data.marked().await?.iter().any(|m| m.bucket == bucket) {
            return Err(DataBucketError::NotMarked);
        }
        let admin = self.data_adapter().await?;
        let lake = admin.buckets().await.map_err(DataBucketError::Lake)?;
        match refusing_rules(&lake.buckets, bucket) {
            None => {
                return Err(DataBucketError::Lake(LakeError::Unavailable(format!(
                    "the lifecycle of {bucket} was not read"
                ))))
            }
            Some(rules) if !rules.is_empty() => {
                return Err(DataBucketError::LayersLifecycle(rules))
            }
            Some(_) => {}
        }
        let new = match store.mark(bucket, by, self.clock.now()).await? {
            LayersMarked::Marked => true,
            LayersMarked::Already => false,
            LayersMarked::NotMarked => return Err(DataBucketError::NotMarked),
        };
        if new {
            self.audit_data_bucket(bucket, "layers", by, origin).await?;
            tracing::info!(bucket, "a data bucket marked for layers");
            self.notice_layers_step(bucket, LayersStep::TellingLake)
                .await;
        }
        let keys = self.layers_keys(bucket).await?;
        if let Err(e) = admin.set_layers(bucket, &keys).await {
            self.notice_layers_step(bucket, LayersStep::LakeRefused(e.to_string()))
                .await;
            return Err(DataBucketError::Lake(e));
        }
        if new {
            // The platform makes its catalogs; the lake's notices round
            // ends it once the bucket's table catalog holds tables.
            self.notice_layers_step(bucket, LayersStep::WaitingCatalogs)
                .await;
        }
        self.tell_data_buckets().await;
        Ok(new)
    }

    /// `bucket`'s query-engine key.
    async fn layers_keys(&self, bucket: &str) -> Result<LakeKeys, DataBucketError> {
        let (keys, _) = self
            .layers_store()?
            .keys(bucket)
            .await?
            .ok_or(DataBucketError::NotMarked)?;
        Ok(LakeKeys {
            access_key: keys.access_key,
            secret_key: keys.secret_key,
        })
    }

    /// Refuses unmarking a layers bucket that holds tables (asking the
    /// lake; refused too when the lake does not answer); its engine's
    /// access key when `bucket` is a layers bucket.
    pub(super) async fn refuse_unmark_with_tables(
        &self,
        bucket: &str,
    ) -> Result<Option<String>, DataBucketError> {
        let Some(store) = &self.layers else {
            return Ok(None);
        };
        let Some((keys, _)) = store.keys(bucket).await? else {
            return Ok(None);
        };
        let admin = self.data_adapter().await?;
        let namespaces = admin
            .layers_namespaces(bucket)
            .await
            .map_err(DataBucketError::Lake)?;
        if namespaces.is_empty() {
            Ok(Some(keys.access_key))
        } else {
            Err(DataBucketError::HasTables(namespaces))
        }
    }

    /// Removes an unmarked layers bucket's engine user (logged on failure:
    /// its policy names only that bucket).
    pub(super) async fn forget_layers_user(&self, bucket: &str, access_key: &str) {
        let result = match self.data_adapter().await {
            Ok(admin) => admin
                .drop_layers(bucket, access_key)
                .await
                .map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        if let Err(e) = result {
            tracing::warn!(bucket, error = %e, "an unmarked layers bucket's engine user not removed");
        }
    }

    /// The hourly round's part for the layers buckets: each made again on
    /// the lake; a lifecycle rule on current objects found there is taken
    /// off and audited.
    pub(super) async fn reconcile_layers(&self, admin: &dyn LakeAdmin, layers: &[String]) {
        for bucket in layers {
            let keys = match self.layers_keys(bucket).await {
                Ok(k) => k,
                Err(e) => {
                    tracing::warn!(bucket, error = %e, "a layers bucket's key not read");
                    continue;
                }
            };
            match admin.set_layers(bucket, &keys).await {
                Ok(applied) => {
                    if !applied.stripped.is_empty() {
                        tracing::warn!(bucket, rules = ?applied.stripped,
                            "lifecycle rules on current objects taken off a layers bucket");
                        self.audit_stripped(bucket, &applied.stripped).await;
                    }
                }
                Err(e) => {
                    tracing::warn!(bucket, error = %e, "a layers bucket not told to the lake")
                }
            }
        }
    }

    async fn audit_stripped(&self, bucket: &str, rules: &[String]) {
        let event = NewActionAudit {
            event_type: AuditEventType::ResourceChanged,
            admin_id: None,
            service_account: None,
            job_id: None,
            action: "lake:data-bucket:lifecycle-stripped".into(),
            resource: format!("lake/main/data-bucket/{bucket}"),
            ip: String::new(),
            user_agent: Some(format!("core: rules {}", rules.join(", "))),
            occurred_at: self.clock.now(),
        };
        if let Err(e) = self.record(event).await {
            tracing::warn!(bucket, error = %e, "a lifecycle strip could not be audited");
        }
    }

    /// The layers buckets, for the modules (each key's revision).
    pub async fn layers_buckets(&self) -> Result<Vec<LayersBucket>, DataBucketError> {
        Ok(self.layers_store()?.layers().await?)
    }

    /// `bucket`'s query-engine key, for the quality module's install; `None`
    /// when it is not a layers bucket.
    pub async fn layers_engine_keys(
        &self,
        bucket: &str,
    ) -> Result<Option<(LakeKeys, i64)>, DataBucketError> {
        Ok(self.layers_store()?.keys(bucket).await?.map(|(k, r)| {
            (
                LakeKeys {
                    access_key: k.access_key,
                    secret_key: k.secret_key,
                },
                r,
            )
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lake::{BucketInfo, LifecycleRule};

    #[test]
    fn a_bucket_whose_lifecycle_expires_current_objects_is_refused_by_name() {
        let rule = |id: &str, expire: Option<u32>, noncurrent: Option<u32>| LifecycleRule {
            id: Some(id.into()),
            enabled: true,
            expire_days: expire,
            noncurrent_days: noncurrent,
            ..LifecycleRule::default()
        };
        let lake = [
            BucketInfo {
                name: "datos-a".into(),
                created_at: None,
                lifecycle: Some(vec![rule("keep", None, Some(7))]),
            },
            BucketInfo {
                name: "datos-b".into(),
                created_at: None,
                lifecycle: Some(vec![
                    rule("rot", Some(30), None),
                    rule("keep", None, Some(7)),
                ]),
            },
            BucketInfo {
                name: "datos-c".into(),
                created_at: None,
                lifecycle: None,
            },
        ];
        assert_eq!(refusing_rules(&lake, "datos-a"), Some(vec![]));
        assert_eq!(refusing_rules(&lake, "datos-b"), Some(vec!["rot".into()]));
        assert_eq!(refusing_rules(&lake, "datos-c"), None);
        assert_eq!(refusing_rules(&lake, "gone"), None);
    }
}
