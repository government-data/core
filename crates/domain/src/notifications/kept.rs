//! Notifications as kept, a person's state of them, and the store's port.

use std::time::SystemTime;

use async_trait::async_trait;

use super::{Audience, Fact, NotificationChange, NotificationState, Progress, Texts, STALE_AFTER};
use crate::kernel::{AdminId, RepositoryError};

/// A notification as kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    /// Stable for the key's life.
    pub id: String,
    /// Grows with every change: the stream's event id.
    pub seq: i64,
    pub key: String,
    pub producer: String,
    pub state: NotificationState,
    pub title: Texts,
    pub detail: Option<Texts>,
    pub progress: Option<Progress>,
    pub link: Option<String>,
    /// What the bell lists under it (empty: none).
    pub facts: Vec<Fact>,
    pub audience: Audience,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
    /// When its state last changed (or it came back after a removal): a
    /// person's read or dismissal before it no longer counts.
    pub state_changed_at: SystemTime,
    /// Removed by its producer (kept a while so streams can tell).
    pub removed: bool,
}

/// What a person did with a notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PersonalState {
    pub read_at: Option<SystemTime>,
    pub dismissed_at: Option<SystemTime>,
}

impl PersonalState {
    /// Unread: never read, or its state changed since.
    #[must_use]
    pub fn unread(&self, n: &Notification) -> bool {
        self.read_at.is_none_or(|r| r < n.state_changed_at)
    }

    /// Hidden for the person: dismissed and its state did not change since.
    #[must_use]
    pub fn hidden(&self, n: &Notification) -> bool {
        self.dismissed_at.is_some_and(|d| d >= n.state_changed_at)
    }
}

/// Whether a `running` notification has had no news for [`STALE_AFTER`].
#[must_use]
pub fn stale(n: &Notification, now: SystemTime) -> bool {
    n.state == NotificationState::Running
        && now
            .duration_since(n.updated_at)
            .is_ok_and(|d| d >= STALE_AFTER)
}

/// The outcome of an upsert: the row's id, and whether anything changed (a
/// write identical to what is kept changes nothing: no new event, its age
/// is not renewed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub id: String,
    pub changed: bool,
}

/// Where notifications are kept (the core's PostgreSQL). Every write that
/// changes something announces it (the stream's wake-up).
#[async_trait]
pub trait NotificationStore: Send + Sync {
    /// Apply a producer's change.
    async fn apply(&self, change: &NotificationChange) -> Result<Option<Written>, RepositoryError>;

    /// The live (not removed) notifications, newest change first, at most
    /// `limit`, with `account`'s state of each.
    async fn list(
        &self,
        account: &AdminId,
        limit: u32,
    ) -> Result<Vec<(Notification, PersonalState)>, RepositoryError>;

    /// Every notification changed after `seq` (removed ones included), in
    /// order, at most `limit`, with `account`'s state of each.
    async fn since(
        &self,
        account: &AdminId,
        seq: i64,
        limit: u32,
    ) -> Result<Vec<(Notification, PersonalState)>, RepositoryError>;

    /// One notification by id (removed included).
    async fn get(&self, id: &str) -> Result<Option<Notification>, RepositoryError>;

    /// The newest `seq` given.
    async fn last_seq(&self) -> Result<i64, RepositoryError>;

    /// `account` read `ids` (`None`: every one); announced to its streams.
    async fn mark_read(
        &self,
        account: &AdminId,
        ids: Option<&[String]>,
    ) -> Result<(), RepositoryError>;

    /// `account` dismissed `id`; announced to its streams.
    async fn dismiss(&self, account: &AdminId, id: &str) -> Result<(), RepositoryError>;

    /// Delete what is past [`RETENTION`]: how many.
    async fn purge(&self) -> Result<u64, RepositoryError>;

    /// The keys starting with `prefix` kept `running` (not removed): the
    /// operations a producer follows until they end.
    async fn running_keys(&self, prefix: &str) -> Result<Vec<String>, RepositoryError>;

    /// Remove every notification `producer` wrote (its module was removed
    /// or purged): open panels drop them; how many.
    async fn remove_producer(&self, producer: &str) -> Result<u64, RepositoryError>;
}
