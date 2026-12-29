//! What a person sees of the notifications, over an in-memory store.

use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use domain::notifications::{NotificationState, Texts};
use iam::{Effect, Permissions, Statement};

use super::*;

#[derive(Default)]
struct Kept {
    rows: Mutex<Vec<(Notification, PersonalState)>>,
}

fn at(secs: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 + secs)
}

fn row(seq: i64, audience: Audience) -> Notification {
    Notification {
        id: format!("id-{seq}"),
        seq,
        key: format!("quality:cut:{seq}"),
        producer: "quality".into(),
        state: NotificationState::Running,
        title: Texts {
            es: "Corte".into(),
            en: "Cut".into(),
        },
        detail: None,
        progress: None,
        link: None,
        facts: Vec::new(),
        audience,
        created_at: at(0),
        updated_at: at(u64::try_from(seq).unwrap()),
        state_changed_at: at(0),
        removed: false,
    }
}

#[async_trait]
impl NotificationStore for Kept {
    async fn apply(&self, _: &NotificationChange) -> Result<Option<Written>, RepositoryError> {
        Ok(None)
    }
    async fn list(
        &self,
        _: &AdminId,
        limit: u32,
    ) -> Result<Vec<(Notification, PersonalState)>, RepositoryError> {
        let mut rows: Vec<_> = self
            .rows
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| !n.removed)
            .cloned()
            .collect();
        rows.sort_by_key(|(n, _)| std::cmp::Reverse(n.updated_at));
        rows.truncate(limit as usize);
        Ok(rows)
    }
    async fn since(
        &self,
        _: &AdminId,
        seq: i64,
        limit: u32,
    ) -> Result<Vec<(Notification, PersonalState)>, RepositoryError> {
        let mut rows: Vec<_> = self
            .rows
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n.seq > seq)
            .cloned()
            .collect();
        rows.sort_by_key(|(n, _)| n.seq);
        rows.truncate(limit as usize);
        Ok(rows)
    }
    async fn get(&self, id: &str) -> Result<Option<Notification>, RepositoryError> {
        let rows = self.rows.lock().unwrap();
        Ok(rows
            .iter()
            .find(|(n, _)| n.id == id)
            .map(|(n, _)| n.clone()))
    }
    async fn last_seq(&self) -> Result<i64, RepositoryError> {
        let rows = self.rows.lock().unwrap();
        Ok(rows.iter().map(|(n, _)| n.seq).max().unwrap_or(0))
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
    async fn running_keys(&self, _: &str) -> Result<Vec<String>, RepositoryError> {
        Ok(Vec::new())
    }
    async fn remove_producer(&self, _: &str) -> Result<u64, RepositoryError> {
        Ok(0)
    }
}

fn person(statements: Vec<Statement>) -> iam::Actor {
    iam::Actor::account("p-1", false, Permissions::from_statements(statements))
}

fn on_clientes() -> Audience {
    Audience::Permission {
        action: "quality:ViewResults".into(),
        resource: "dataset/clientes".into(),
    }
}

#[test]
fn the_audience_is_a_permission_judged_now() {
    let admin = iam::Actor::account("a-1", true, Permissions::default());
    let nobody = person(vec![]);
    let viewer = person(vec![Statement::allow(
        &["quality:ViewResults"],
        &["dataset/clientes*"],
    )]);
    let denied = person(vec![
        Statement::allow(&["quality:*"], &["*"]),
        Statement {
            effect: Effect::Deny,
            actions: vec!["quality:ViewResults".into()],
            resources: vec!["dataset/clientes".into()],
        },
    ]);
    assert!(visible(&admin, &Audience::Admin));
    assert!(visible(&admin, &on_clientes()));
    assert!(!visible(&viewer, &Audience::Admin));
    assert!(visible(&viewer, &on_clientes()));
    assert!(!visible(&nobody, &on_clientes()));
    // An explicit deny wins.
    assert!(!visible(&denied, &on_clientes()));
    let other = Audience::Permission {
        action: "quality:ViewResults".into(),
        resource: "dataset/asesores".into(),
    };
    assert!(!visible(&viewer, &other));
}

#[test]
fn an_all_of_audience_needs_every_permission() {
    let m = "quality:ManageSources";
    let both = Audience::AllOf(vec![
        (m.into(), "source/a".into()),
        (m.into(), "source/b".into()),
    ]);
    let admin = iam::Actor::account("a-1", true, Permissions::default());
    let every = person(vec![Statement::allow(&[m], &["source/*"])]);
    let each = person(vec![Statement::allow(&[m], &["source/a", "source/b"])]);
    let one = person(vec![Statement::allow(&[m], &["source/a"])]);
    let denied = person(vec![
        Statement::allow(&[m], &["source/*"]),
        Statement {
            effect: Effect::Deny,
            actions: vec![m.into()],
            resources: vec!["source/b".into()],
        },
    ]);
    assert!(visible(&admin, &both));
    assert!(visible(&every, &both));
    assert!(visible(&each, &both));
    assert!(!visible(&one, &both));
    assert!(!visible(&denied, &both));
    assert!(!visible(&every, &Audience::AllOf(Vec::new())));
}

#[tokio::test]
async fn a_list_holds_what_the_person_may_see_and_has_not_dismissed() {
    let kept = Arc::new(Kept::default());
    {
        let mut rows = kept.rows.lock().unwrap();
        rows.push((row(1, on_clientes()), PersonalState::default()));
        rows.push((row(2, Audience::Admin), PersonalState::default()));
        let read = PersonalState {
            read_at: Some(at(10)),
            dismissed_at: None,
        };
        rows.push((row(3, on_clientes()), read));
        let dismissed = PersonalState {
            read_at: Some(at(10)),
            dismissed_at: Some(at(10)),
        };
        rows.push((row(4, on_clientes()), dismissed));
    }
    let service = NotificationsService::new(kept.clone());
    let viewer = person(vec![Statement::allow(&["quality:ViewResults"], &["*"])]);
    let list = service.list_for(&viewer).await.unwrap();
    let seqs: Vec<i64> = list.items.iter().map(|(n, _)| n.seq).collect();
    assert_eq!(seqs, vec![3, 1]);
    assert_eq!(list.unread, 1);
    assert_eq!(list.last_seq, 4);

    let admin = iam::Actor::account("a-1", true, Permissions::default());
    let list = service.list_for(&admin).await.unwrap();
    assert_eq!(list.items.len(), 3);

    // Replay after seq 1: only what the viewer may see, removed included.
    kept.rows.lock().unwrap()[0].0.removed = true;
    let (replay, last) = service.replay_for(&viewer, 1).await.unwrap();
    let seqs: Vec<i64> = replay.unwrap().iter().map(|(n, _)| n.seq).collect();
    assert_eq!((seqs, last), (vec![3, 4], 4));
    let (replay, _) = service.replay_for(&viewer, 0).await.unwrap();
    assert!(replay.unwrap()[0].0.removed);
}

#[tokio::test]
async fn the_hub_hands_a_change_to_every_stream() {
    let kept = Arc::new(Kept::default());
    kept.rows
        .lock()
        .unwrap()
        .push((row(7, Audience::Admin), PersonalState::default()));
    let service = NotificationsService::new(kept);
    let mut a = service.subscribe();
    let mut b = service.subscribe();
    service.notified(Some("id-7"));
    for rx in [&mut a, &mut b] {
        match tokio::time::timeout(Duration::from_secs(2), rx.recv()).await {
            Ok(Ok(HubEvent::Changed(n))) => assert_eq!(n.seq, 7),
            other => panic!("{other:?}"),
        }
    }
    service.notified(Some("account:p-1"));
    assert!(matches!(a.recv().await, Ok(HubEvent::Personal(p)) if p == "p-1"));
    service.notified(None);
    assert!(matches!(a.recv().await, Ok(HubEvent::Resync)));
}
