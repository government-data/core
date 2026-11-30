//! Which audit events a reader asks for (decision 0092): a period, some
//! event types, a part of who did it or of the resource, and the page
//! after a given event. Every part is optional; an empty filter keeps
//! every event.

use std::time::SystemTime;

use crate::{AuditEventType, AuditId};

/// What to keep of the audit log, newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuditFilter {
    /// Events at or after this instant.
    pub from: Option<SystemTime>,
    /// Events before this instant.
    pub to: Option<SystemTime>,
    /// Events of these types; empty for every type.
    pub event_types: Vec<AuditEventType>,
    /// A part of who did it, ignoring case: the account's display name or
    /// email, or the service account.
    pub actor: Option<String>,
    /// A part of the resource.
    pub resource: Option<String>,
    /// The page after this event, in the same order; an unknown id keeps
    /// nothing.
    pub before: Option<AuditId>,
}
