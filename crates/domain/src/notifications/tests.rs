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
        facts: Vec::new(),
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
fn an_audience_may_be_an_action_of_a_module_that_relies_on_the_producer() {
    let also = vec!["quality:ViewSources".to_string()];
    let a = Audience::checked_also(
        "orchestrator",
        "quality:ViewSources",
        "source/sqlserver",
        &also,
    )
    .unwrap();
    assert_eq!(
        a,
        Audience::Permission {
            action: "quality:ViewSources".into(),
            resource: "source/sqlserver".into()
        }
    );
    assert!(Audience::checked_also("orchestrator", "quality:ApproveRules", "*", &also).is_err());
    assert!(Audience::checked_also("orchestrator", "admin:ManageUsers", "*", &also).is_err());
    assert!(Audience::checked_also("orchestrator", "orchestrator:ViewFlows", "*", &also).is_ok());
}

#[test]
fn an_all_of_audience_checks_each_and_drops_duplicates() {
    let m = "quality:ManageSources";
    let a = Audience::all_of(
        "quality",
        &[(m, "source/a"), (m, "source/b"), (m, "source/a")],
        &[],
    )
    .unwrap();
    assert_eq!(
        a,
        Audience::AllOf(vec![
            (m.into(), "source/a".into()),
            (m.into(), "source/b".into())
        ])
    );
    // One left is a plain permission.
    assert_eq!(
        Audience::all_of("quality", &[(m, "source/a"), (m, "source/a")], &[]).unwrap(),
        Audience::Permission {
            action: m.into(),
            resource: "source/a".into()
        }
    );
    assert!(Audience::all_of("quality", &[], &[]).is_err());
    assert!(
        Audience::all_of("quality", &[(m, "source/a"), ("admin:Configure", "*")], &[]).is_err()
    );
    assert!(Audience::all_of("quality", &[(m, "source/a"), (m, "")], &[]).is_err());
    let many: Vec<String> = (0..=ALL_OF_MAX).map(|i| format!("source/{i}")).collect();
    let many: Vec<(&str, &str)> = many.iter().map(|r| (m, r.as_str())).collect();
    assert!(Audience::all_of("quality", &many, &[]).is_err());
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

#[test]
fn facts_are_short_plain_and_few() {
    let f = Fact::checked(" Desde ", "From", " 1.4.1 ").unwrap();
    assert_eq!((f.label.es.as_str(), f.value.as_str()), ("Desde", "1.4.1"));
    // A comparison is text, not a tag.
    assert!(Fact::checked("Requiere", "Requires", ">=1.4.0, <1.5.0").is_ok());
    let long_label = "x".repeat(FACT_LABEL_MAX + 1);
    let long_value = "v".repeat(FACT_VALUE_MAX + 1);
    for (es, en, value, why) in [
        (
            "",
            "From",
            "1",
            Invalid {
                field: "facts.label",
                why: "empty",
            },
        ),
        (
            long_label.as_str(),
            "From",
            "1",
            Invalid {
                field: "facts.label",
                why: "length",
            },
        ),
        (
            "Desde",
            "Fr\nom",
            "1",
            Invalid {
                field: "facts.label",
                why: "character",
            },
        ),
        (
            "Desde",
            "From",
            " ",
            Invalid {
                field: "facts.value",
                why: "empty",
            },
        ),
        (
            "Desde",
            "From",
            long_value.as_str(),
            Invalid {
                field: "facts.value",
                why: "length",
            },
        ),
        (
            "Desde",
            "From",
            "a\nb",
            Invalid {
                field: "facts.value",
                why: "character",
            },
        ),
        (
            "Desde",
            "From",
            "<b>1</b>",
            Invalid {
                field: "facts.value",
                why: "markup",
            },
        ),
        (
            "Desde",
            "From",
            "[x](https://e.x)",
            Invalid {
                field: "facts.value",
                why: "markup",
            },
        ),
    ] {
        assert_eq!(Fact::checked(es, en, value).unwrap_err(), why, "{value}");
    }
    assert!(Fact::checked("Valor", "Value", &"v".repeat(FACT_VALUE_MAX)).is_ok());
    let twelve = vec![f.clone(); FACTS_MAX];
    assert_eq!(checked_facts(twelve).unwrap().len(), FACTS_MAX);
    let thirteen = vec![f; FACTS_MAX + 1];
    assert_eq!(checked_facts(thirteen).unwrap_err().field, "facts");
}

#[test]
fn the_cores_own_values_are_made_fit() {
    assert_eq!(
        fact_value(" a\nb\t<c> [d](e) ").as_deref(),
        Some("a b ‹c> [d] (e)")
    );
    assert_eq!(fact_value("\n "), None);
    let long = fact_value(&"y".repeat(FACT_VALUE_MAX * 2)).unwrap();
    assert_eq!(long.chars().count(), FACT_VALUE_MAX);
    assert!(Fact::checked("L", "L", &long).is_ok());
    assert!(Fact::checked("L", "L", &fact_value("<b> [x](y)").unwrap()).is_ok());
}

#[test]
fn a_time_fact_is_a_utc_moment_and_a_link_fact_a_path_of_the_shell() {
    let t = Fact::checked_kind("Desde", "Since", "2026-12-24T10:05:00Z", FactKind::Time).unwrap();
    assert_eq!(t.kind, FactKind::Time);
    for bad in [
        "2026-12-24 10:05 UTC",
        "2026-12-24T10:05:00+05:00",
        "2026-13-24T10:05:00Z",
        "2026-12-24T25:05:00Z",
        "2026-12-24T10:05:00",
    ] {
        assert_eq!(
            Fact::checked_kind("Desde", "Since", bad, FactKind::Time).unwrap_err(),
            Invalid {
                field: "facts.value",
                why: "time"
            },
            "{bad}"
        );
    }
    let l = Fact::checked_kind("Regla", "Rule", "/apps/observability/x", FactKind::Link).unwrap();
    assert_eq!(l.kind, FactKind::Link);
    for bad in ["https://evil.test/", "//evil.test", "/%2Fevil"] {
        assert!(
            Fact::checked_kind("Regla", "Rule", bad, FactKind::Link).is_err(),
            "{bad}"
        );
    }
    assert_eq!(FactKind::parse("link"), Ok(FactKind::Link));
    assert!(FactKind::parse("html").is_err());
    assert_eq!(Fact::checked("a", "a", "v").unwrap().kind, FactKind::Text);
}
