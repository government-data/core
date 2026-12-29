//! The platform's notifications (decision 0113): what a person may see of
//! them (the audience judged with the platform's IAM at delivery), and the
//! [`Hub`] that hands each change to the live streams of this API process.
//!
//! One `LISTEN` per process ([`NotificationsService::notified`] is fed by
//! the store's channel): a change's id is read once and broadcast; each
//! stream keeps what its person may see.

mod alert_notes;
mod lake_notes;
#[cfg(test)]
pub(crate) mod memory;
mod update_notes;

use std::sync::Arc;

use domain::notifications::{
    Audience, Notification, NotificationChange, NotificationStore, PersonalState, Written,
};
use domain::{AdminId, RepositoryError};
use tokio::sync::broadcast;

pub use alert_notes::{alert_key, alert_notification, ALERT_KEY_PREFIX};
pub use lake_notes::LAKE_KEY_PREFIX;
pub(crate) use lake_notes::*;
pub use update_notes::{report_notifications, update_notifications, UPDATES_PAGE};

/// A moment as a time fact (`YYYY-MM-DDTHH:MM:SSZ`): the bell shows it
/// in the reader's language and zone, as it shows when a notification
/// started (decision 0113: every time of the panel in one zone).
pub(crate) fn time_fact(
    label: domain::notifications::Texts,
    t: chrono::DateTime<chrono::Utc>,
) -> domain::notifications::Fact {
    domain::notifications::Fact {
        label,
        value: t.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        kind: domain::notifications::FactKind::Time,
    }
}

/// The most a person's list holds.
pub const LIST_LIMIT: u32 = 200;

/// The most a stream replays at once; past it, the browser is told to read
/// the list again.
pub const REPLAY_LIMIT: u32 = 500;

/// How many changes wait for a slow stream before it must catch up from the
/// store.
const HUB_CAPACITY: usize = 256;

/// Whether `actor` may see a notification for `audience`: `admin` is the
/// role; a permission is judged as a request would be (deny unless allowed,
/// an explicit deny wins); "all of" needs every one of them.
#[must_use]
pub fn visible(actor: &iam::Actor, audience: &Audience) -> bool {
    match audience {
        Audience::Admin => actor.is_admin,
        Audience::Permission { action, resource } => actor.can(action, resource),
        Audience::AllOf(all) => {
            !all.is_empty()
                && all
                    .iter()
                    .all(|(action, resource)| actor.can(action, resource))
        }
    }
}

/// What the live streams are told.
#[derive(Debug, Clone)]
pub enum HubEvent {
    /// A notification changed (or was removed): as it is now.
    Changed(Arc<Notification>),
    /// A person's read state changed (another tab, another device): their
    /// streams tell the browser to read the list again.
    Personal(String),
    /// Something may have been missed (the listener reconnected): every
    /// stream catches up from the store.
    Resync,
}

/// A person's list: newest change first, without what they dismissed.
#[derive(Debug, Clone)]
pub struct PersonalList {
    pub items: Vec<(Notification, PersonalState)>,
    pub unread: usize,
    /// The newest change given: a stream opened after it starts there.
    pub last_seq: i64,
}

/// The modules installed now, as the update agent last told them: a
/// module removed may no longer write (decision 0113, slice 3).
#[async_trait::async_trait]
pub trait InstalledModules: Send + Sync {
    /// Their names; empty before the agent told any.
    async fn installed_names(&self) -> Result<Vec<String>, String>;
}

#[async_trait::async_trait]
impl InstalledModules for crate::UpdatesService {
    async fn installed_names(&self) -> Result<Vec<String>, String> {
        Ok(self
            .installed_modules()
            .await?
            .into_iter()
            .map(|m| m.name)
            .collect())
    }
}

/// The use cases.
#[derive(Clone)]
pub struct NotificationsService {
    store: Arc<dyn NotificationStore>,
    hub: broadcast::Sender<HubEvent>,
    installed: Option<Arc<dyn InstalledModules>>,
}

impl std::fmt::Debug for NotificationsService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NotificationsService")
            .finish_non_exhaustive()
    }
}

impl NotificationsService {
    pub fn new(store: Arc<dyn NotificationStore>) -> Self {
        let (hub, _) = broadcast::channel(HUB_CAPACITY);
        Self {
            store,
            hub,
            installed: None,
        }
    }

    /// A module writes only while it is installed.
    #[must_use]
    pub fn with_installed(mut self, installed: Arc<dyn InstalledModules>) -> Self {
        self.installed = Some(installed);
        self
    }

    /// Whether `module` may write now: it is installed, or the agent has
    /// not told the installed modules yet (a fresh install), or they could
    /// not be read (logged: the bell is not a reason to refuse a module).
    pub async fn module_may_write(&self, module: &str) -> bool {
        let Some(installed) = &self.installed else {
            return true;
        };
        match installed.installed_names().await {
            Ok(names) => names.is_empty() || names.iter().any(|n| n == module),
            Err(e) => {
                tracing::warn!(module, error = %e, "the installed modules could not be read");
                true
            }
        }
    }

    /// Remove every notification of `producer` (its module was removed or
    /// purged): how many.
    pub async fn remove_producer(&self, producer: &str) -> Result<u64, RepositoryError> {
        self.store.remove_producer(producer).await
    }

    /// The store, for the routes that read it as it is.
    #[must_use]
    pub fn store(&self) -> &Arc<dyn NotificationStore> {
        &self.store
    }

    /// Listen to every change from now on.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<HubEvent> {
        self.hub.subscribe()
    }

    /// A producer's change (a module's `PUT`/`DELETE /v1/notifications`).
    pub async fn apply(
        &self,
        change: &NotificationChange,
    ) -> Result<Option<Written>, RepositoryError> {
        self.store.apply(change).await
    }

    /// What `actor` sees now.
    pub async fn list_for(&self, actor: &iam::Actor) -> Result<PersonalList, RepositoryError> {
        let account = AdminId::new(actor.admin_id.clone());
        // Read the newest seq first: a change committed meanwhile is given
        // again by the stream, never lost.
        let last_seq = self.store.last_seq().await?;
        let all = self.store.list(&account, LIST_LIMIT * 4).await?;
        let items: Vec<_> = all
            .into_iter()
            .filter(|(n, p)| visible(actor, &n.audience) && !p.hidden(n))
            .take(LIST_LIMIT as usize)
            .collect();
        let unread = items.iter().filter(|(n, p)| p.unread(n)).count();
        Ok(PersonalList {
            items,
            unread,
            last_seq,
        })
    }

    /// What `actor` may see of the changes after `seq`, in order (removed
    /// ones included, so the browser drops them); `None` when there are more
    /// than [`REPLAY_LIMIT`] (read the list again).
    pub async fn replay_for(
        &self,
        actor: &iam::Actor,
        seq: i64,
    ) -> Result<(Option<Vec<(Notification, PersonalState)>>, i64), RepositoryError> {
        let account = AdminId::new(actor.admin_id.clone());
        let changes = self.store.since(&account, seq, REPLAY_LIMIT + 1).await?;
        let last = changes.last().map_or(seq, |(n, _)| n.seq);
        if changes.len() > REPLAY_LIMIT as usize {
            return Ok((None, last));
        }
        let visible = changes
            .into_iter()
            .filter(|(n, _)| visible(actor, &n.audience))
            .collect();
        Ok((Some(visible), last))
    }

    /// `account` read `ids`, or every one.
    pub async fn mark_read(
        &self,
        account: &AdminId,
        ids: Option<&[String]>,
    ) -> Result<(), RepositoryError> {
        self.store.mark_read(account, ids).await
    }

    /// `account` dismissed `id`.
    pub async fn dismiss(&self, account: &AdminId, id: &str) -> Result<(), RepositoryError> {
        self.store.dismiss(account, id).await
    }

    /// Delete what is past its days: how many.
    pub async fn purge(&self) -> Result<u64, RepositoryError> {
        self.store.purge().await
    }

    /// The store's channel said something: `Some(id)` a notification
    /// changed, `Some("account:<id>")` a person's read state did, `None` the
    /// listener (re)connected. Reads the notification once for every stream.
    pub fn notified(&self, payload: Option<&str>) {
        let Some(payload) = payload else {
            let _ = self.hub.send(HubEvent::Resync);
            return;
        };
        if let Some(account) = payload.strip_prefix("account:") {
            let _ = self.hub.send(HubEvent::Personal(account.to_string()));
            return;
        }
        let this = self.clone();
        let id = payload.to_string();
        tokio::spawn(async move {
            match this.store.get(&id).await {
                Ok(Some(n)) => {
                    let _ = this.hub.send(HubEvent::Changed(Arc::new(n)));
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!(error = %e, "a notification could not be read");
                    let _ = this.hub.send(HubEvent::Resync);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests;
