use super::*;
use serde_json::json;

fn report(v: serde_json::Value) -> DaemonReport {
    serde_json::from_value(v).unwrap()
}

fn upserts(changes: &[NotificationChange]) -> Vec<&NotificationWrite> {
    changes
        .iter()
        .filter_map(|c| match c {
            NotificationChange::Upsert(w) => Some(w.as_ref()),
            NotificationChange::Remove(_) | NotificationChange::Finish(_) => None,
        })
        .collect()
}

#[test]
fn an_update_under_way_is_one_running_row_that_advances() {
    let draining = report(json!({"phase": "draining", "target": {"version": "1.4.2"},
                                 "progress": "2 flujos corriendo"}));
    let changes = update_notifications(None, &draining);
    let w = upserts(&changes)[0];
    assert_eq!(w.key.as_str(), "core:update:1.4.2");
    assert_eq!(w.state, NotificationState::Running);
    assert_eq!(w.title.es, "Actualizando a la versión 1.4.2");
    assert_eq!(w.title.en, "Updating to version 1.4.2");
    let p = w.progress.as_ref().unwrap();
    assert_eq!((p.step, p.steps), (Some(1), Some(4)));
    assert_eq!(p.stage.as_ref().unwrap().en, "Waiting for the running work");
    assert_eq!(w.detail.as_ref().unwrap().es, "2 flujos corriendo");
    assert_eq!(w.link.as_deref(), Some(UPDATES_PAGE));
    assert_eq!(
        w.audience,
        Audience::Permission {
            action: "admin:ManageUpdates".into(),
            resource: "*".into()
        }
    );

    let verifying = report(json!({"phase": "verifying", "target": {"version": "1.4.2"}}));
    let changes = update_notifications(Some(&draining), &verifying);
    let w = upserts(&changes)[0];
    assert_eq!(w.key.as_str(), "core:update:1.4.2");
    let p = w.progress.as_ref().unwrap();
    assert_eq!((p.step, p.steps), (Some(4), Some(4)));

    // Going back: a stage, no count.
    let back = report(json!({"phase": "rolling_back", "target": {"version": "1.4.2"}}));
    let changes = update_notifications(Some(&verifying), &back);
    let p = upserts(&changes)[0].progress.clone().unwrap();
    assert_eq!((p.step, p.steps), (None, None));
    assert_eq!(p.stage.unwrap().es, "Volviendo a la versión anterior");
}

#[test]
fn the_outcome_ends_the_same_row_once() {
    let at = "2026-12-24T10:00:00Z";
    let verifying = report(json!({"phase": "verifying", "target": {"version": "1.4.2"}}));
    let done = report(json!({"phase": "idle", "installed_version": "1.4.2",
        "last": {"kind": "updated", "version": "1.4.2", "from": "1.4.1",
                 "detail": "all\u{7} good", "at": at}}));
    let changes = update_notifications(Some(&verifying), &done);
    let w = upserts(&changes)[0];
    assert_eq!(w.key.as_str(), "core:update:1.4.2");
    assert_eq!(w.state, NotificationState::Done);
    assert_eq!(w.title.en, "Updated to version 1.4.2");
    assert_eq!(w.detail.as_ref().unwrap().en, "all  good");
    // The offer of that version goes.
    assert!(changes.iter().any(|c| matches!(c,
        NotificationChange::Remove(k) if k.as_str() == "core:update-available:1.4.2")));
    // The next report brings the same outcome: nothing.
    assert!(update_notifications(Some(&done), &done).is_empty());

    for (kind, state) in [
        ("rolled_back", NotificationState::Failed),
        ("critical", NotificationState::Failed),
        ("failed", NotificationState::Failed),
        ("postponed", NotificationState::Notice),
    ] {
        let r = report(
            json!({"phase": "idle", "last": {"kind": kind, "version": "1.4.3",
            "from": "1.4.2", "detail": "", "at": at}}),
        );
        let changes = update_notifications(Some(&done), &r);
        let w = upserts(&changes)[0];
        assert_eq!(
            (w.key.as_str(), w.state),
            ("core:update:1.4.3", state),
            "{kind}"
        );
        assert!(w.detail.is_none());
    }
}

#[test]
fn a_new_version_offered_is_a_notice_once() {
    let idle = report(json!({"phase": "idle"}));
    let offered = report(json!({"phase": "idle", "available": {"version": "1.4.5"}}));
    let changes = update_notifications(Some(&idle), &offered);
    let w = upserts(&changes)[0];
    assert_eq!(w.key.as_str(), "core:update-available:1.4.5");
    assert_eq!(w.state, NotificationState::Notice);
    assert_eq!(w.title.es, "La versión 1.4.5 está disponible");
    assert!(update_notifications(Some(&offered), &offered).is_empty());
    // Nothing offered, nothing written.
    assert!(update_notifications(None, &idle).is_empty());
}

fn facts(w: &NotificationWrite) -> Vec<(String, String, String)> {
    w.facts
        .iter()
        .map(|f| (f.label.es.clone(), f.label.en.clone(), f.value.clone()))
        .collect()
}

#[test]
fn update_notifications_carry_their_facts() {
    let applying = report(json!({"phase": "applying", "installed_version": "1.4.1",
        "target": {"version": "1.4.2"}, "phase_since": "2026-12-24T10:05:00Z"}));
    let changes = update_notifications(None, &applying);
    let f = facts(upserts(&changes)[0]);
    assert_eq!(
        f.iter()
            .map(|(_, en, v)| (en.as_str(), v.as_str()))
            .collect::<Vec<_>>(),
        [
            ("From version", "1.4.1"),
            ("To version", "1.4.2"),
            ("Agent's phase", "applying"),
            ("In this phase since", "2026-12-24T10:05:00Z"),
        ]
    );
    assert_eq!(f[0].0, "Desde la versión");

    let at = "2026-12-24T10:20:00Z";
    let failed = report(json!({"phase": "idle", "installed_version": "1.4.1",
        "last": {"kind": "rolled_back", "version": "1.4.2", "from": "1.4.1",
                 "detail": "verify failed: <lake> down\n\nLast lines of x:\nboom", "at": at}}));
    let changes = update_notifications(Some(&applying), &failed);
    let f = facts(upserts(&changes)[0]);
    assert_eq!(
        f.iter()
            .map(|(_, en, v)| (en.as_str(), v.as_str()))
            .collect::<Vec<_>>(),
        [
            ("From version", "1.4.1"),
            ("To version", "1.4.2"),
            ("Ended", "2026-12-24T10:20:00Z"),
            ("Reason", "verify failed: ‹lake> down"),
        ]
    );
    // Every fact passes the checks a module's would.
    for (es, en, v) in &f {
        assert!(
            domain::notifications::Fact::checked(es, en, v).is_ok(),
            "{v}"
        );
    }

    // Done: no reason.
    let done = report(json!({"phase": "idle", "installed_version": "1.4.2",
        "last": {"kind": "updated", "version": "1.4.2", "from": "1.4.1",
                 "detail": "updated from 1.4.1 to 1.4.2", "at": at}}));
    let changes = update_notifications(Some(&failed), &done);
    let f = facts(upserts(&changes)[0]);
    assert_eq!(f.len(), 3);
    assert!(f.iter().all(|(_, en, _)| en != "Reason"));

    let offered = report(json!({"phase": "idle", "installed_version": "1.4.2",
        "available": {"version": "1.4.5"}}));
    let changes = update_notifications(Some(&done), &offered);
    let f = facts(upserts(&changes)[0]);
    assert_eq!(
        f.iter()
            .map(|(_, en, v)| (en.as_str(), v.as_str()))
            .collect::<Vec<_>>(),
        [("Installed version", "1.4.2"), ("To version", "1.4.5")]
    );
}
