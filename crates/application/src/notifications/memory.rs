//! An in-memory [`NotificationStore`] for the producers' tests: it applies
//! changes as the PostgreSQL store does (an identical upsert changes
//! nothing, a finish only a kept row in another state, a removal is soft).

use std::sync::Mutex;
use std::time::SystemTime;

use async_trait::async_trait;
use domain::notifications::{
    Notification, NotificationChange, NotificationStore, PersonalState, Written,
};
use domain::{AdminId, RepositoryError};

/// The rows kept, and how many writes changed something.
#[derive(Default)]
pub(crate) struct Memory {
    pub rows: Mutex<Vec<Notification>>,
    pub writes: Mutex<u32>,
}

impl Memory {
    /// The live row of `key`.
    pub(crate) fn get_key(&self, key: &str) -> Option<Notification> {
        self.rows
            .lock()
            .unwrap()
            .iter()
            .find(|n| n.key == key && !n.removed)
            .cloned()
    }

    /// How many writes changed something.
    pub(crate) fn changes(&self) -> u32 {
        *self.writes.lock().unwrap()
    }
}

fn same(n: &Notification, w: &domain::notifications::NotificationWrite) -> bool {
    !n.removed
        && n.state == w.state
        && n.title == w.title
        && n.detail == w.detail
        && n.progress == w.progress
        && n.link == w.link
        && n.facts == w.facts
        && n.audience == w.audience
}

#[async_trait]
impl NotificationStore for Memory {
    async fn apply(&self, change: &NotificationChange) -> Result<Option<Written>, RepositoryError> {
        let mut rows = self.rows.lock().unwrap();
        let now = SystemTime::now();
        let seq = i64::try_from(rows.len()).unwrap_or(0) + 1;
        let out = match change {
            NotificationChange::Upsert(w) => {
                if let Some(n) = rows.iter_mut().find(|n| n.key == w.key.as_str()) {
                    if same(n, w) {
                        return Ok(Some(Written {
                            id: n.id.clone(),
                            changed: false,
                        }));
                    }
                    if n.state != w.state || n.removed {
                        n.state_changed_at = now;
                    }
                    n.state = w.state;
                    n.title = w.title.clone();
                    n.detail = w.detail.clone();
                    n.progress = w.progress.clone();
                    n.link = w.link.clone();
                    n.facts = w.facts.clone();
                    n.audience = w.audience.clone();
                    n.removed = false;
                    n.updated_at = now;
                    Some(Written {
                        id: n.id.clone(),
                        changed: true,
                    })
                } else {
                    let id = format!("id-{seq}");
                    rows.push(Notification {
                        id: id.clone(),
                        seq,
                        key: w.key.as_str().to_string(),
                        producer: w.key.producer().to_string(),
                        state: w.state,
                        title: w.title.clone(),
                        detail: w.detail.clone(),
                        progress: w.progress.clone(),
                        link: w.link.clone(),
                        facts: w.facts.clone(),
                        audience: w.audience.clone(),
                        created_at: now,
                        updated_at: now,
                        state_changed_at: now,
                        removed: false,
                    });
                    Some(Written { id, changed: true })
                }
            }
            NotificationChange::Finish(f) => rows
                .iter_mut()
                .find(|n| n.key == f.key.as_str() && !n.removed && n.state != f.state)
                .map(|n| {
                    n.state = f.state;
                    n.title.es = format!("{}{}", f.title_prefix.es, n.title.es);
                    n.title.en = format!("{}{}", f.title_prefix.en, n.title.en);
                    n.facts.extend(f.facts.iter().cloned());
                    Written {
                        id: n.id.clone(),
                        changed: true,
                    }
                }),
            NotificationChange::Remove(key) => rows
                .iter_mut()
                .find(|n| n.key == key.as_str() && !n.removed)
                .map(|n| {
                    n.removed = true;
                    Written {
                        id: n.id.clone(),
                        changed: true,
                    }
                }),
        };
        if out.as_ref().is_some_and(|w| w.changed) {
            *self.writes.lock().unwrap() += 1;
        }
        Ok(out)
    }
    async fn list(
        &self,
        _: &AdminId,
        _: u32,
    ) -> Result<Vec<(Notification, PersonalState)>, RepositoryError> {
        Ok(self
            .rows
            .lock()
            .unwrap()
            .iter()
            .filter(|n| !n.removed)
            .map(|n| (n.clone(), PersonalState::default()))
            .collect())
    }
    async fn since(
        &self,
        _: &AdminId,
        _: i64,
        _: u32,
    ) -> Result<Vec<(Notification, PersonalState)>, RepositoryError> {
        Ok(Vec::new())
    }
    async fn get(&self, id: &str) -> Result<Option<Notification>, RepositoryError> {
        Ok(self
            .rows
            .lock()
            .unwrap()
            .iter()
            .find(|n| n.id == id)
            .cloned())
    }
    async fn last_seq(&self) -> Result<i64, RepositoryError> {
        Ok(0)
    }
    async fn mark_read(&self, _: &AdminId, _: Option<&[String]>) -> Result<(), RepositoryError> {
        Ok(())
    }
    async fn dismiss(&self, _: &AdminId, _: &str) -> Result<(), RepositoryError> {
        Ok(())
    }
    async fn purge(&self) -> Result<u64, RepositoryError> {
        Ok(0)
    }
    async fn running_keys(&self, prefix: &str) -> Result<Vec<String>, RepositoryError> {
        Ok(self
            .rows
            .lock()
            .unwrap()
            .iter()
            .filter(|n| {
                n.key.starts_with(prefix)
                    && !n.removed
                    && n.state == domain::notifications::NotificationState::Running
            })
            .map(|n| n.key.clone())
            .collect())
    }
    async fn remove_producer(&self, producer: &str) -> Result<u64, RepositoryError> {
        let mut rows = self.rows.lock().unwrap();
        let mut count = 0;
        for n in rows
            .iter_mut()
            .filter(|n| n.producer == producer && !n.removed)
        {
            n.removed = true;
            count += 1;
        }
        Ok(count)
    }
}
