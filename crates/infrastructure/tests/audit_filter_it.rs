//! The audit log as its pages read it (decision 0092): [`PgAuditRepository::list`]
//! with each filter, who did it named from the account, and a page after a
//! given event, against a real, ephemeral, freshly migrated Postgres.

use std::time::{Duration, SystemTime};

use domain::{AdminId, AuditEventType, AuditFilter, AuditId, AuditRepository, NewActionAudit};
use infrastructure::PgAuditRepository;

const BASE: u64 = 1_800_000_000;

fn at(secs: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(BASE + secs)
}

fn action(event_type: AuditEventType, resource: &str, secs: u64) -> NewActionAudit {
    NewActionAudit {
        event_type,
        admin_id: None,
        service_account: None,
        job_id: None,
        action: "quality:ManageSources".to_string(),
        resource: resource.to_string(),
        ip: "203.0.113.1".to_string(),
        user_agent: None,
        occurred_at: at(secs),
    }
}

/// Four events, one a second: a source changed by Ana (an account), a
/// dataset deleted by a service account, a source created by nobody known,
/// and a dataset changed by Ana.
async fn seeded() -> (testkit::TestDb, PgAuditRepository) {
    let db = testkit::spawn_test_db().await;
    let ana: String = sqlx::query_scalar(
        "INSERT INTO admin_users (email, password_hash, role, display_name) \
         VALUES ('ana@example.com', 'x', 'user', 'Ana Example') RETURNING id::text",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    let repo = PgAuditRepository::new(db.pool.clone());
    let mut first = action(AuditEventType::ResourceChanged, "source/core", 0);
    first.admin_id = Some(AdminId::new(ana.clone()));
    let mut second = action(AuditEventType::ResourceDeleted, "dataset/loans", 1);
    second.service_account = Some("sa-reports".to_string());
    let third = action(AuditEventType::ResourceCreated, "source/ledger", 2);
    let mut fourth = action(AuditEventType::ResourceChanged, "dataset/loans", 3);
    fourth.admin_id = Some(AdminId::new(ana));
    for event in [first, second, third, fourth] {
        repo.record_action(&event).await.unwrap();
    }
    (db, repo)
}

fn resources(events: &[domain::AuditEvent]) -> Vec<String> {
    events
        .iter()
        .map(|e| e.resource.clone().unwrap_or_default())
        .collect()
}

#[tokio::test]
async fn an_empty_filter_keeps_every_event_newest_first_with_who_did_it() {
    let (_db, repo) = seeded().await;
    let all = repo.list(&AuditFilter::default(), 10).await.unwrap();
    assert_eq!(
        resources(&all),
        [
            "dataset/loans",
            "source/ledger",
            "dataset/loans",
            "source/core"
        ]
    );
    let actors: Vec<_> = all.iter().map(|e| e.actor.as_deref()).collect();
    assert_eq!(
        actors,
        [
            Some("Ana Example"),
            None,
            Some("sa-reports"),
            Some("Ana Example")
        ]
    );
}

#[tokio::test]
async fn each_filter_keeps_only_its_events() {
    let (_db, repo) = seeded().await;
    let list = |filter: AuditFilter| {
        let repo = repo.clone();
        async move { resources(&repo.list(&filter, 10).await.unwrap()) }
    };
    let period = AuditFilter {
        from: Some(at(1)),
        to: Some(at(3)),
        ..AuditFilter::default()
    };
    assert_eq!(list(period).await, ["source/ledger", "dataset/loans"]);
    let types = AuditFilter {
        event_types: vec![
            AuditEventType::ResourceDeleted,
            AuditEventType::ResourceCreated,
        ],
        ..AuditFilter::default()
    };
    assert_eq!(list(types).await, ["source/ledger", "dataset/loans"]);
    let actor = AuditFilter {
        actor: Some("ANA".to_string()),
        ..AuditFilter::default()
    };
    assert_eq!(list(actor).await, ["dataset/loans", "source/core"]);
    let by_email = AuditFilter {
        actor: Some("ana@example".to_string()),
        ..AuditFilter::default()
    };
    assert_eq!(list(by_email).await.len(), 2);
    let service = AuditFilter {
        actor: Some("reports".to_string()),
        ..AuditFilter::default()
    };
    assert_eq!(list(service).await, ["dataset/loans"]);
    let resource = AuditFilter {
        resource: Some("source/".to_string()),
        ..AuditFilter::default()
    };
    assert_eq!(list(resource).await, ["source/ledger", "source/core"]);
}

#[tokio::test]
async fn a_page_starts_after_the_given_event() {
    let (_db, repo) = seeded().await;
    let first = repo.list(&AuditFilter::default(), 2).await.unwrap();
    let after = AuditFilter {
        before: Some(first[1].id.clone()),
        ..AuditFilter::default()
    };
    let next = repo.list(&after, 2).await.unwrap();
    assert_eq!(resources(&next), ["dataset/loans", "source/core"]);
    let unknown = AuditFilter {
        before: Some(AuditId::new("00000000-0000-0000-0000-000000000000")),
        ..AuditFilter::default()
    };
    assert!(repo.list(&unknown, 10).await.unwrap().is_empty());
}
