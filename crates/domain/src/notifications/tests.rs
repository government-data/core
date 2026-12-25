use std::time::{Duration, SystemTime};

use super::*;

fn note(state: NotificationState, changed: SystemTime, updated: SystemTime) -> Notification {
    Notification {
        id: "n".into(),
        seq: 1,
        key: "core:update:1.4.2".into(),
        producer: "core".into(),
        state,
        title: Texts::default(),
        detail: None,
        progress: None,
        link: None,
        audience: Audience::Admin,
        created_at: changed,
        updated_at: updated,
        state_changed_at: changed,
        removed: false,
    }
}

#[test]
fn a_key_is_its_producers_own() {
    let key = NotificationKey::parse("quality", "quality:cut:0f1e-2a").unwrap();
    assert_eq!(key.producer(), "quality");
    assert_eq!(key.as_str(), "quality:cut:0f1e-2a");
    assert!(NotificationKey::parse("core", "core:update:1.4.2").is_ok());
    for (producer, raw) in [
        ("quality", "core:update:1"),
        ("quality", "qualityx:cut:1"),
        ("quality", "cut:1"),
        ("quality", "quality"),
        ("quality", "quality:"),
        ("quality", "quality:a/b"),
        ("quality", "quality:a b"),
        ("quality", ""),
        ("Quality", "Quality:a"),
    ] {
        assert!(NotificationKey::parse(producer, raw).is_err(), "{raw}");
    }
    let long = format!("quality:{}", "a".repeat(KEY_MAX));
    assert_eq!(
        NotificationKey::parse("quality", &long).unwrap_err().why,
        "length"
    );
}

#[test]
fn texts_need_both_languages() {
    let t = Texts::checked(" Hola ", "Hello", "title", 10, false).unwrap();
    assert_eq!((t.es.as_str(), t.en.as_str()), ("Hola", "Hello"));
    assert!(Texts::checked("", "Hello", "title", 10, false).is_err());
    assert!(Texts::checked("Hola", " ", "title", 10, false).is_err());
    assert!(Texts::checked(&"á".repeat(11), "x", "title", 10, false).is_err());
    assert!(Texts::checked("a\nb", "x", "title", 10, false).is_err());
    assert!(Texts::checked("a\nb", "x", "detail", 10, true).is_ok());
    assert!(Texts::checked("a\u{7}b", "x", "detail", 10, true).is_err());
}

#[test]
fn steps_go_together_and_in_range() {
    assert!(Progress::checked(None, None, None).is_ok());
    assert!(Progress::checked(None, Some(2), Some(4)).is_ok());
    assert!(Progress::checked(None, Some(4), Some(4)).is_ok());
    for (n, m) in [
        (Some(0), Some(4)),
        (Some(5), Some(4)),
        (Some(1), None),
        (None, Some(3)),
    ] {
        assert!(Progress::checked(None, n, m).is_err(), "{n:?} {m:?}");
    }
    assert!(Progress::checked(None, Some(1), Some(STEPS_MAX + 1)).is_err());
}

#[test]
fn an_audience_is_the_producers_own_actions() {
    let a = Audience::checked("quality", "quality:ViewResults", "dataset/clientes").unwrap();
    assert_eq!(
        a,
        Audience::Permission {
            action: "quality:ViewResults".into(),
            resource: "dataset/clientes".into()
        }
    );
    assert!(Audience::checked("quality", "admin:ManageUsers", "*").is_err());
    assert!(Audience::checked("quality", "orchestrator:Run", "*").is_err());
    assert!(Audience::checked("quality", "quality:", "*").is_err());
    assert!(Audience::checked("quality", "quality:View*", "*").is_err());
    assert!(Audience::checked("quality", "quality:View", "").is_err());
    // The core's own actions are `admin:`.
    assert!(Audience::checked("core", "admin:ManageUpdates", "*").is_ok());
}

#[test]
fn a_link_is_a_path_of_the_shell() {
    for good in ["/settings/updates", "/apps/quality/cuts?d=a#x", "/"] {
        assert_eq!(checked_link(good).unwrap(), good);
    }
    for bad in [
        "https://evil.example",
        "//evil.example",
        "/\\evil.example",
        "/%2F%2Fevil",
        "/%5cevil",
        "settings",
        "/a b",
        "/a\tb",
        "javascript:alert(1)",
        "",
    ] {
        assert!(checked_link(bad).is_err(), "{bad}");
    }
    assert!(checked_link(&format!("/{}", "a".repeat(LINK_MAX))).is_err());
}

#[test]
fn reading_counts_until_the_state_changes() {
    let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
    let n = note(NotificationState::Running, t0, t0);
    let mut p = PersonalState::default();
    assert!(p.unread(&n));
    p.read_at = Some(t0 + Duration::from_secs(1));
    assert!(!p.unread(&n));
    // It failed after the read: unread again.
    let later = note(NotificationState::Failed, t0 + Duration::from_secs(5), t0);
    assert!(p.unread(&later));
    // Dismissed: hidden, until its state changes.
    p.dismissed_at = Some(t0 + Duration::from_secs(2));
    assert!(p.hidden(&n));
    assert!(!p.hidden(&later));
}

#[test]
fn a_running_operation_without_news_is_stale() {
    let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
    let n = note(NotificationState::Running, t0, t0);
    assert!(!stale(&n, t0 + STALE_AFTER - Duration::from_secs(1)));
    assert!(stale(&n, t0 + STALE_AFTER));
    let done = note(NotificationState::Done, t0, t0);
    assert!(!stale(&done, t0 + STALE_AFTER * 3));
    assert!(done.state.finished() && !n.state.finished());
}

#[test]
fn states_read_back() {
    for s in ["running", "done", "failed", "notice"] {
        assert_eq!(NotificationState::parse(s).unwrap().as_str(), s);
    }
    assert!(NotificationState::parse("cancelled").is_err());
}
