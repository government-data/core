//! What a cut's extraction reports (decision 0035, point 3): names, types
//! and counts, as the run's manifest keeps them.

use serde::{Deserialize, Serialize};

/// An `extract` job's report: names, types and counts, never a value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractReport {
    /// `YYYY-MM-DD`: the cut's date.
    pub cut: String,
    pub duration_ms: i64,
    /// The source's table, as the mapping names it.
    pub source: String,
    /// The source's columns as the extraction saw them.
    pub schema: Vec<SourceColumn>,
    /// Each range read (a key range or a partition) and its rows.
    pub ranges: Vec<RangeRead>,
    /// The bronze snapshot it committed, by Iceberg id (text, as
    /// [`crate::report::SnapshotRead`]).
    pub snapshot: String,
    /// The silver snapshot it committed (decision 0061); none from an older
    /// worker, or a mapping silver could not take.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub silver_snapshot: Option<String>,
}

/// A source column: its name and its type as the source declares it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceColumn {
    pub name: String,
    #[serde(rename = "type")]
    pub data_type: String,
}

/// One range of an extraction and the rows it read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RangeRead {
    pub range: String,
    pub rows: i64,
}

impl ExtractReport {
    /// A report that can be true: a snapshot id, a duration and rows that
    /// are not negative.
    pub fn is_valid(&self) -> bool {
        self.snapshot.parse::<i64>().is_ok()
            && self
                .silver_snapshot
                .as_ref()
                .is_none_or(|s| s.parse::<i64>().is_ok())
            && self.duration_ms >= 0
            && self.ranges.iter().all(|r| r.rows >= 0)
    }
}
