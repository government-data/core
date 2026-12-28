//! The lake's buckets and its data buckets (quality decision 0114,
//! amendment of 2026-12-22): `GET /buckets` (every bucket, with a data
//! bucket's lifecycle rules), `PUT /buckets/{name}` (made unless there;
//! never an internal one) and `PUT /data-buckets` (the buckets modules may
//! read: the STS issuer's ceiling holds reading them, nothing more; and
//! the layers buckets, whose tables jobs write as in the warehouse).
//!
//! Layers per bucket (quality decision 0114, amendment of 2026-12-22,
//! later): a data bucket marked for layers holds Iceberg tables of its own.
//! `PUT /layers/{name}` with [`LayersSetup`] makes it a table bucket,
//! versioned, with its query engine's own user (only that bucket and its
//! table catalog) and takes the lifecycle rules that would expire or move
//! current objects off it ([`LayersApplied`]: RustFS 1.0.7 does not apply
//! lifecycle to a table bucket's tables, and a rule that did would break
//! them); `GET /layers/{name}/tables` names its namespaces ([`LayersTables`]:
//! a bucket holding tables is never unmarked); `DELETE
//! /layers/{name}?access_key=` removes the engine's user.

use serde::{Deserialize, Serialize};

use super::BASE;

/// `GET`: [`Buckets`].
pub fn buckets_path() -> String {
    format!("{BASE}/buckets")
}

/// `PUT` (no body): [`BucketMade`].
pub fn bucket_path(name: &str) -> String {
    format!("{BASE}/buckets/{name}")
}

/// `PUT` with [`DataBuckets`]: [`DataBuckets`] as applied.
pub fn data_buckets_path() -> String {
    format!("{BASE}/data-buckets")
}

/// `PUT` with [`LayersSetup`]: [`LayersApplied`]; `DELETE` with
/// `?access_key=`: the engine's user and its policy removed (`204`).
pub fn layers_path(name: &str) -> String {
    format!("{BASE}/layers/{name}")
}

/// `GET`: [`LayersTables`].
pub fn layers_tables_path(name: &str) -> String {
    format!("{BASE}/layers/{name}/tables")
}

/// A layers bucket made so: its query engine's keys.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayersSetup {
    pub engine: super::Credentials,
}

impl std::fmt::Debug for LayersSetup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LayersSetup(…)")
    }
}

/// What making a layers bucket did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayersApplied {
    /// The lifecycle rules taken off (their ids, or `#n` by position):
    /// each expired or moved current objects.
    #[serde(default)]
    pub stripped: Vec<String>,
    /// Its tables whose table maintenance (RustFS's) is on.
    #[serde(default)]
    pub maintained: u32,
}

/// A layers bucket's namespaces.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayersTables {
    pub namespaces: Vec<String>,
}

/// Every bucket of the lake.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Buckets {
    pub buckets: Vec<BucketInfo>,
}

/// One bucket: its name and, for a bucket that is not internal, its
/// lifecycle's rules as the lake has them (`None`: not read).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BucketInfo {
    pub name: String,
    /// When the lake made it (RFC 3339), if it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle: Option<Vec<LifecycleRule>>,
}

/// One lifecycle rule, summarised: what it expires and after how long.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LifecycleRule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The objects it applies to (empty: every object).
    #[serde(default)]
    pub prefix: String,
    pub enabled: bool,
    /// Current objects expire this many days after they were written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expire_days: Option<u32>,
    /// Earlier versions expire this many days after they were replaced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noncurrent_days: Option<u32>,
    /// Current objects expire on this date.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expire_date: Option<String>,
    /// Current objects move to another storage class after this many days.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition_days: Option<u32>,
}

impl LifecycleRule {
    /// Whether it expires or moves current objects (what a layers bucket
    /// refuses), enabled. Earlier versions and delete markers are not
    /// current objects.
    #[must_use]
    pub fn touches_current(&self) -> bool {
        self.enabled
            && (self.expire_days.is_some()
                || self.expire_date.is_some()
                || self.transition_days.is_some())
    }

    /// Its id, or `#n` (`n` from 1) by its place.
    #[must_use]
    pub fn named(&self, place: usize) -> String {
        self.id.clone().unwrap_or_else(|| format!("#{}", place + 1))
    }
}

/// The rules of `rules` a layers bucket refuses, named. Pure.
#[must_use]
pub fn current_rules(rules: &[LifecycleRule]) -> Vec<String> {
    rules
        .iter()
        .enumerate()
        .filter(|(_, r)| r.touches_current())
        .map(|(i, r)| r.named(i))
        .collect()
}

/// A bucket asked for: made now, or there already.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BucketMade {
    pub made: bool,
}

/// The data buckets, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataBuckets {
    pub buckets: Vec<String>,
    /// Those of them marked for layers: the STS issuer's ceiling holds on
    /// each what it holds on the warehouse (jobs' tables in it).
    #[serde(default)]
    pub layers: Vec<String>,
}

/// Reads the rules of an S3 `LifecycleConfiguration` document, in their
/// order; a document that is not one gives none. Pure.
#[must_use]
pub fn lifecycle_rules(xml: &str) -> Vec<LifecycleRule> {
    let mut out = Vec::new();
    for rule in between_all(xml, "Rule") {
        let inner = |outer: &str, inner: &str| {
            between_all(&rule, outer)
                .first()
                .and_then(|o| between_all(o, inner).first().cloned())
        };
        let days = |outer: &str, tag: &str| inner(outer, tag).and_then(|d| d.trim().parse().ok());
        let prefix = between_all(&rule, "Filter")
            .first()
            .and_then(|f| between_all(f, "Prefix").first().cloned())
            .or_else(|| between_all(&rule, "Prefix").first().cloned())
            .unwrap_or_default();
        out.push(LifecycleRule {
            id: between_all(&rule, "ID").first().cloned(),
            prefix,
            enabled: between_all(&rule, "Status").first().map(String::as_str) == Some("Enabled"),
            expire_days: days("Expiration", "Days"),
            noncurrent_days: days("NoncurrentVersionExpiration", "NoncurrentDays"),
            expire_date: inner("Expiration", "Date"),
            transition_days: days("Transition", "Days")
                .or_else(|| inner("Transition", "Date").map(|_| 0)),
        });
    }
    out
}

fn between_all(s: &str, tag: &str) -> Vec<String> {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(i) = rest.find(&open) {
        let after = &rest[i + open.len()..];
        let Some(j) = after.find(&close) else { break };
        out.push(after[..j].to_string());
        rest = &after[j + close.len()..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lifecycle_is_read_rule_by_rule() {
        let xml = "<LifecycleConfiguration><Rule><ID>rot</ID><Status>Enabled</Status>\
            <Filter><Prefix>entregas/</Prefix></Filter><Expiration><Days>30</Days></Expiration>\
            </Rule><Rule><ID>old</ID><Status>Disabled</Status><Filter></Filter>\
            <NoncurrentVersionExpiration><NoncurrentDays>7</NoncurrentDays>\
            </NoncurrentVersionExpiration></Rule></LifecycleConfiguration>";
        let rules = lifecycle_rules(xml);
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].prefix, "entregas/");
        assert_eq!(rules[0].expire_days, Some(30));
        assert!(rules[0].enabled);
        assert_eq!(rules[1].noncurrent_days, Some(7));
        assert!(!rules[1].enabled && rules[1].prefix.is_empty());
        assert!(lifecycle_rules("not xml").is_empty());
    }

    #[test]
    fn a_layers_bucket_refuses_what_expires_or_moves_current_objects() {
        let xml = "<LifecycleConfiguration>\
            <Rule><ID>rot</ID><Status>Enabled</Status><Expiration><Days>30</Days></Expiration></Rule>\
            <Rule><Status>Enabled</Status><Transition><Days>10</Days><StorageClass>X</StorageClass></Transition></Rule>\
            <Rule><ID>off</ID><Status>Disabled</Status><Expiration><Days>1</Days></Expiration></Rule>\
            <Rule><ID>keep</ID><Status>Enabled</Status><Expiration><ExpiredObjectDeleteMarker>true</ExpiredObjectDeleteMarker></Expiration>\
            <NoncurrentVersionExpiration><NoncurrentDays>7</NoncurrentDays></NoncurrentVersionExpiration></Rule>\
            <Rule><ID>day</ID><Status>Enabled</Status><Expiration><Date>2027-01-01T00:00:00Z</Date></Expiration></Rule>\
            </LifecycleConfiguration>";
        let rules = lifecycle_rules(xml);
        assert_eq!(rules[1].transition_days, Some(10));
        assert_eq!(
            rules[4].expire_date.as_deref(),
            Some("2027-01-01T00:00:00Z")
        );
        assert_eq!(current_rules(&rules), ["rot", "#2", "day"]);
    }
}
