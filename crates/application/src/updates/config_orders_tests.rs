//! Orders from Settings: queued, handed once, outcomes kept, aged.

use chrono::{Duration, TimeZone, Utc};

use super::super::tests::MemoryMaintenance;
use super::super::{UpdatesService, UpdatesStore};
use super::{NewConfigOrder, OrderOutcome, OrderState, SeedOptions, SeedPasswords};

fn service() -> UpdatesService {
    let store: std::sync::Arc<dyn UpdatesStore> = std::sync::Arc::new(MemoryMaintenance::default());
    UpdatesService::new(store)
}

fn upload() -> NewConfigOrder {
    NewConfigOrder::Upload {
        name: "configuration-0.1.3.tar.gz".into(),
        archive: b"bytes".to_vec(),
        sums: "ab  configuration-0.1.3.tar.gz\n".into(),
    }
}

fn seed() -> NewConfigOrder {
    NewConfigOrder::Seed {
        options: SeedOptions {
            server: "10.80.0.1".into(),
            port: Some(1433),
            source: Some("sqlserver".into()),
            ..SeedOptions::default()
        },
        passwords: SeedPasswords {
            sql_password: "s3cret".into(),
            reader_password: "r3ader".into(),
        },
    }
}

#[test]
fn an_order_is_handed_once_and_its_passwords_go_with_it() {
    let s = service();
    let now = Utc.with_ymd_and_hms(2026, 12, 28, 10, 0, 0).unwrap();
    let v = s
        .queue_config_order(seed(), "admin@example.org", now)
        .unwrap();
    assert_eq!(v.state, OrderState::Queued);
    let body = s.take_config_order(now).unwrap();
    assert_eq!(body["passwords"]["sql_password"], "s3cret");
    assert!(s.take_config_order(now).is_none(), "handed once");
    let listed = format!("{:?}", s.config_orders(now));
    assert!(!listed.contains("s3cret"), "the page never sees a password");
    let done = s
        .config_order_done(
            &v.id,
            OrderOutcome {
                ok: true,
                lines: vec!["sown".into()],
                ..OrderOutcome::default()
            },
            now,
        )
        .unwrap();
    assert_eq!(done.state, OrderState::Done);
    assert!(s
        .config_order_done(&v.id, OrderOutcome::default(), now)
        .is_err());
}

#[test]
fn an_upload_carries_its_archive_and_a_queued_order_expires() {
    let s = service();
    let now = Utc.with_ymd_and_hms(2026, 12, 28, 10, 0, 0).unwrap();
    let v = s
        .queue_config_order(upload(), "admin@example.org", now)
        .unwrap();
    let later = now + Duration::minutes(31);
    assert_eq!(s.config_orders(later)[0].state, OrderState::Expired);
    assert!(s.take_config_order(later).is_none());
    let w = s
        .queue_config_order(upload(), "admin@example.org", later)
        .unwrap();
    let body = s.take_config_order(later).unwrap();
    assert_eq!(body["id"], w.id);
    assert_eq!(body["archive"], "Ynl0ZXM=");
    assert_ne!(v.id, w.id);
}

#[test]
fn bad_fields_are_refused() {
    let s = service();
    let now = Utc::now();
    let bad = NewConfigOrder::Upload {
        name: "../x.tar.gz".into(),
        archive: b"x".to_vec(),
        sums: "x".into(),
    };
    assert!(s.queue_config_order(bad, "a", now).is_err());
    let NewConfigOrder::Seed { options, .. } = seed() else {
        unreachable!()
    };
    let no_password = NewConfigOrder::Seed {
        options,
        passwords: SeedPasswords::default(),
    };
    assert!(s.queue_config_order(no_password, "a", now).is_err());
}
