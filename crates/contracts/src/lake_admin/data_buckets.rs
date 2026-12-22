//! The lake's buckets and its data buckets (quality decision 0114,
//! amendment of 2026-12-22): `GET /buckets` (every bucket, with a data
//! bucket's lifecycle rules), `PUT /buckets/{name}` (made unless there;
//! never an internal one) and `PUT /data-buckets` (the buckets modules may
//! read: the STS issuer's ceiling holds reading them, nothing more).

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
}

/// Reads the rules of an S3 `LifecycleConfiguration` document, in their
/// order; a document that is not one gives none. Pure.
#[must_use]
pub fn lifecycle_rules(xml: &str) -> Vec<LifecycleRule> {
    let mut out = Vec::new();
    for rule in between_all(xml, "Rule") {
        let days = |outer: &str, inner: &str| {
            between_all(&rule, outer)
                .first()
                .and_then(|o| between_all(o, inner).first().cloned())
                .and_then(|d| d.trim().parse().ok())
        };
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
}
