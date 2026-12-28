//! What a job or a call may do in a lake, said in neutral terms (decision
//! 0078, point 3): never in a lake's policy language. The lake's adapter
//! writes a grant in its own dialect; the core sends that policy with STS
//! `AssumeRole`. Pure: no I/O, no vendor name.

use serde::{Deserialize, Serialize};

/// How much of the warehouse a grant reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LakeRead {
    /// Nothing.
    #[default]
    Nothing,
    /// The catalog and the tables' metadata, no data file: no row.
    Metadata,
    /// Every object and every table's metadata of the warehouse.
    Warehouse,
}

/// One table of the warehouse, where the catalog says its files are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LakeTable {
    pub namespace: String,
    pub name: String,
    /// The table's prefix in the warehouse (`tables/<uuid>`), as the
    /// catalog answered it: never as a worker says.
    pub location: String,
}

/// What a grant allows in one warehouse. Every list may be empty; a grant
/// with nothing in it allows nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LakeGrant {
    pub warehouse: String,
    #[serde(default)]
    pub read: LakeRead,
    /// Namespaces where tables may be created and committed.
    #[serde(default)]
    pub create_tables_in: Vec<String>,
    /// Tables committed to, their files written and deleted.
    #[serde(default)]
    pub write_tables: Vec<LakeTable>,
    /// Tables dropped with their files, and their namespace once empty.
    #[serde(default)]
    pub drop_tables: Vec<LakeTable>,
    /// Whether namespaces may be made in the catalog.
    #[serde(default)]
    pub make_namespaces: bool,
    /// A prefix under which objects may be written, once each; not read.
    #[serde(default)]
    pub write_objects_under: Option<String>,
    /// A prefix under which objects may be deleted (a module emptying its
    /// own prefix: quality decision 0114, a files source deleted). Left
    /// out when none, so an adapter that predates it reads the same grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_objects_under: Option<String>,
    /// A prefix under which objects may be read and listed, nothing else
    /// (quality decision 0114, amendment of 2026-12-22: a files source over
    /// a data bucket, `warehouse` naming that bucket); empty, the whole
    /// bucket. Left out when none, as `delete_objects_under`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_objects_under: Option<String>,
    /// Namespaces whose views may be dropped, and then the namespace
    /// itself (a retired layers bucket's gold: quality decision 0114,
    /// layers per bucket); no table nor object. Left out when none, so an
    /// adapter that predates it reads a grant with only these as one that
    /// allows nothing (and refuses it).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drop_views_in: Vec<String>,
}

/// Why a grant cannot be written in any lake's dialect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LakeGrantError {
    /// The warehouse is not a bucket's name (3 to 63 of `a-z`, `0-9`, `-`).
    Warehouse,
    /// A namespace or table name is not `a-z`, `0-9`, `_`, starting with a
    /// letter.
    Name(String),
    /// A location or prefix is absolute, empty, or climbs out (`..`).
    Path(String),
}

impl std::fmt::Display for LakeGrantError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Warehouse => f.write_str("the warehouse is not a bucket's name"),
            Self::Name(n) => write!(f, "not a namespace or table name: {n:?}"),
            Self::Path(p) => write!(f, "not a relative path in the warehouse: {p:?}"),
        }
    }
}

impl std::error::Error for LakeGrantError {}

impl LakeGrant {
    /// A grant on `warehouse` that allows nothing yet.
    pub fn on(warehouse: &str) -> Self {
        Self {
            warehouse: warehouse.to_string(),
            ..Self::default()
        }
    }

    /// Reading the whole warehouse.
    pub fn read_only(warehouse: &str) -> Self {
        Self {
            read: LakeRead::Warehouse,
            ..Self::on(warehouse)
        }
    }

    /// The catalog and the tables' metadata, no row.
    pub fn metadata(warehouse: &str) -> Self {
        Self {
            read: LakeRead::Metadata,
            ..Self::on(warehouse)
        }
    }

    /// Whether it allows nothing at all.
    pub fn is_empty(&self) -> bool {
        self.read == LakeRead::Nothing
            && self.create_tables_in.is_empty()
            && self.write_tables.is_empty()
            && self.drop_tables.is_empty()
            && !self.make_namespaces
            && self.write_objects_under.is_none()
            && self.delete_objects_under.is_none()
            && self.read_objects_under.is_none()
            && self.drop_views_in.is_empty()
    }

    /// Whether every name and path in it can be written in a policy as it
    /// is: nothing a lake's dialect would read as a pattern or a way out.
    pub fn check(&self) -> Result<(), LakeGrantError> {
        if !is_bucket(&self.warehouse) {
            return Err(LakeGrantError::Warehouse);
        }
        for namespace in self.create_tables_in.iter().chain(&self.drop_views_in) {
            name(namespace)?;
        }
        for table in self.write_tables.iter().chain(&self.drop_tables) {
            name(&table.namespace)?;
            name(&table.name)?;
            path(&table.location)?;
        }
        for prefix in self
            .write_objects_under
            .iter()
            .chain(&self.delete_objects_under)
        {
            path(prefix)?;
        }
        if let Some(prefix) = self.read_objects_under.as_deref().filter(|p| !p.is_empty()) {
            path(prefix)?;
        }
        Ok(())
    }

    /// Reading and listing `bucket`'s objects under `prefix` alone (empty:
    /// the whole bucket), nothing written, no catalog.
    pub fn read_under(bucket: &str, prefix: &str) -> Self {
        Self {
            read_objects_under: Some(prefix.to_string()),
            ..Self::on(bucket)
        }
    }
}

fn is_bucket(s: &str) -> bool {
    (3..=63).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-')
}

fn name(s: &str) -> Result<(), LakeGrantError> {
    let mut bytes = s.bytes();
    let first = bytes.next().is_some_and(|b| b.is_ascii_lowercase());
    let rest = bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if first && rest && s.len() <= 128 {
        Ok(())
    } else {
        Err(LakeGrantError::Name(s.to_string()))
    }
}

fn path(s: &str) -> Result<(), LakeGrantError> {
    let parts_ok = s.trim_end_matches('/').split('/').all(|part| {
        !part.is_empty()
            && part != ".."
            && part != "."
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    });
    if parts_ok && !s.starts_with('/') {
        Ok(())
    } else {
        Err(LakeGrantError::Path(s.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WH: &str = "qd-lake";

    fn table() -> LakeTable {
        LakeTable {
            namespace: "clients_bronze".into(),
            name: "clients".into(),
            location: "tables/2537f6fb-9b6a-4f5b-be14-25ce1f655da7".into(),
        }
    }

    #[test]
    fn a_grant_round_trips_through_json() {
        let grant = LakeGrant {
            create_tables_in: vec!["clients_bronze".into()],
            write_tables: vec![table()],
            drop_tables: vec![table()],
            make_namespaces: true,
            write_objects_under: Some("manifests/".into()),
            delete_objects_under: Some("quality/landing/x/".into()),
            drop_views_in: vec!["quality_gold".into()],
            ..LakeGrant::read_only(WH)
        };
        let json = serde_json::to_string(&grant).unwrap();
        assert!(json.contains(r#""read":"warehouse""#), "{json}");
        let back: LakeGrant = serde_json::from_str(&json).unwrap();
        assert_eq!(back, grant);
        assert_eq!(back.check(), Ok(()));
    }

    #[test]
    fn what_is_left_out_allows_nothing() {
        let grant: LakeGrant = serde_json::from_str(&format!(r#"{{"warehouse":"{WH}"}}"#)).unwrap();
        assert!(grant.is_empty());
        assert_eq!(grant, LakeGrant::on(WH));
        assert!(!LakeGrant::metadata(WH).is_empty());
        assert_eq!(LakeGrant::metadata(WH).read, LakeRead::Metadata);
    }

    #[test]
    fn a_warehouse_must_be_a_buckets_name() {
        for bad in ["", "ab", "Upper", "-lead", "trail-", "a*b", "qd/lake"] {
            assert_eq!(
                LakeGrant::on(bad).check(),
                Err(LakeGrantError::Warehouse),
                "{bad}"
            );
        }
        assert_eq!(LakeGrant::on(WH).check(), Ok(()));
    }

    #[test]
    fn names_and_paths_are_never_patterns_or_ways_out() {
        let with = |f: &dyn Fn(&mut LakeGrant)| {
            let mut grant = LakeGrant::on(WH);
            f(&mut grant);
            grant.check()
        };
        assert!(matches!(
            with(&|g| g.drop_views_in = vec!["gold*".into()]),
            Err(LakeGrantError::Name(_))
        ));
        assert!(!LakeGrant {
            drop_views_in: vec!["quality_gold".into()],
            ..LakeGrant::on(WH)
        }
        .is_empty());
        assert!(matches!(
            with(&|g| g.create_tables_in = vec!["*".into()]),
            Err(LakeGrantError::Name(_))
        ));
        assert!(matches!(
            with(&|g| g.create_tables_in = vec!["1st".into()]),
            Err(LakeGrantError::Name(_))
        ));
        for bad in ["/tables/x", "tables/../other", "tables/*", "", "tables//x"] {
            let mut t = table();
            t.location = bad.into();
            assert!(
                matches!(
                    with(&|g| g.write_tables = vec![t.clone()]),
                    Err(LakeGrantError::Path(_))
                ),
                "{bad}"
            );
        }
        assert!(matches!(
            with(&|g| g.write_objects_under = Some("../x".into())),
            Err(LakeGrantError::Path(_))
        ));
        assert_eq!(
            with(&|g| g.write_objects_under = Some("manifests/".into())),
            Ok(())
        );
        for bad in ["../x", "/abs", "a/*", ""] {
            assert!(
                matches!(
                    with(&|g| g.delete_objects_under = Some(bad.into())),
                    Err(LakeGrantError::Path(_))
                ),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_read_under_a_prefix_is_checked_and_left_out_when_none() {
        let read = LakeGrant::read_under("files", "ventas/2026/");
        assert!(!read.is_empty());
        assert_eq!(read.check(), Ok(()));
        assert_eq!(LakeGrant::read_under("files", "").check(), Ok(()));
        for bad in ["../x/", "/abs/", "a/*/", "a b/"] {
            assert!(
                matches!(
                    LakeGrant::read_under("files", bad).check(),
                    Err(LakeGrantError::Path(_))
                ),
                "{bad}"
            );
        }
        let json = serde_json::to_string(&LakeGrant::read_only(WH)).unwrap();
        assert!(!json.contains("read_objects_under"), "{json}");
        let back: LakeGrant = serde_json::from_str(&serde_json::to_string(&read).unwrap()).unwrap();
        assert_eq!(back, read);
    }

    #[test]
    fn a_grant_with_no_deletion_reads_as_before() {
        // An adapter that predates `delete_objects_under` gets the same JSON.
        let json = serde_json::to_string(&LakeGrant::read_only(WH)).unwrap();
        assert!(!json.contains("delete_objects_under"), "{json}");
        let only_delete = LakeGrant {
            delete_objects_under: Some("quality/landing/x/".into()),
            ..LakeGrant::on(WH)
        };
        assert!(!only_delete.is_empty());
    }
}
