//! A view of personal data in the audit trail (decision 0069): the action's
//! audit, with the view's reason and what it showed. Never a value.

use std::time::SystemTime;

use crate::{AdminId, NewActionAudit};

/// A view's reason and shape, as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewShown {
    /// The purpose's key (`quality_review`), checked by the caller against
    /// the purposes offered; a stored key may be one no longer offered.
    pub purpose: String,
    /// A ticket or case number, as given.
    pub reference: Option<String>,
    /// How many rows the answer showed.
    pub rows_shown: u32,
    /// The names of the columns or fields shown, in order.
    pub fields_shown: Vec<String>,
}

/// A new view to persist: who, what, on what and its job (`action.job_id`),
/// with its reason and shape.
#[derive(Debug, Clone)]
pub struct NewViewAudit {
    pub action: NewActionAudit,
    pub shown: ViewShown,
}

/// The IAM action a read of silver is recorded under: silver's columns are
/// a source's values (decision 0064), read whole only with it.
pub const SILVER_READ_ACTION: &str = "quality:ViewPersonalData";

/// A person's query that read a dataset's silver tables through the query
/// engine, as the engine reported it (decision 0089's amendment): stored
/// as a `silver_read` row with no reason (none is asked), the query's id
/// in `reference` and the statement's SHA-256 in `statement_digest`.
/// Never the statement's text nor a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSilverRead {
    /// The person whose query it was.
    pub admin_id: AdminId,
    /// The machine client that reported it.
    pub reporter: String,
    /// The dataset whose silver it read: the row's `pipeline/<dataset>`.
    pub dataset: String,
    /// The engine's query id: one row per query and dataset.
    pub query_id: String,
    /// The statement's SHA-256, lower-case hex.
    pub statement_digest: String,
    /// How many rows the query answered.
    pub rows_shown: u32,
    /// The silver columns it read, by name.
    pub fields_shown: Vec<String>,
    /// The address the engine saw the query come from, or empty.
    pub ip: String,
    /// The client the engine saw (its `source`), if any.
    pub user_agent: Option<String>,
    /// When the query was created.
    pub occurred_at: SystemTime,
}

/// A read through the query engine, as stored: its query, its statement's
/// digest and its shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineRead {
    pub query_id: Option<String>,
    pub statement_digest: String,
    pub rows_shown: u32,
    pub fields_shown: Vec<String>,
}
