//! The lake's notifications as written: running while under way, ends only
//! onto a row kept running, texts in both languages, Settings → Lake.

use domain::notifications::{NotificationChange, NotificationState, NotificationWrite};

use super::*;

fn upsert(c: Option<NotificationChange>) -> NotificationWrite {
    match c {
        Some(NotificationChange::Upsert(w)) => *w,
        other => panic!("not an upsert: {other:?}"),
    }
}

fn both_languages(w: &NotificationWrite) {
    assert!(!w.title.es.is_empty() && !w.title.en.is_empty());
    assert_ne!(w.title.es, w.title.en, "{}", w.title.es);
    assert!(!w.title.es.contains("app.notifications"), "{}", w.title.es);
    assert_eq!(w.link.as_deref(), Some(LAKE_PAGE));
    assert_eq!(
        w.audience,
        domain::notifications::Audience::Permission {
            action: "admin:ManageMachines".into(),
            resource: "*".into(),
        }
    );
}

#[test]
fn a_layers_bucket_runs_through_its_stages_and_ends_only_when_followed() {
    let w = upsert(layers_note("datos-a", &LayersStep::TellingLake, false));
    assert_eq!(w.key.as_str(), "core:lake:layers:datos-a");
    assert_eq!(w.state, NotificationState::Running);
    let p = w.progress.clone().unwrap();
    assert_eq!((p.step, p.steps), (Some(2), Some(4)));
    both_languages(&w);
    assert!(w.facts.iter().any(|f| f.value.contains("gold_datos_a")));
    let w = upsert(layers_note("datos-a", &LayersStep::WaitingCatalogs, false));
    assert_eq!(w.progress.unwrap().step, Some(3));
    let refused = upsert(layers_note(
        "datos-a",
        &LayersStep::LakeRefused("403 forbidden".into()),
        false,
    ));
    assert_eq!(refused.state, NotificationState::Failed);
    assert_eq!(refused.detail.unwrap().es, "403 forbidden");
    let ready = LayersStep::Ready(vec!["quality_gold".into()]);
    assert!(layers_note("datos-a", &ready, false).is_none());
    let done = upsert(layers_note("datos-a", &ready, true));
    assert_eq!(done.state, NotificationState::Done);
    assert!(layers_note("datos-a", &LayersStep::Unmarked, false).is_none());
    assert!(matches!(
        layers_note("datos-a", &LayersStep::Unmarked, true),
        Some(NotificationChange::Remove(_))
    ));
}

#[test]
fn a_copy_counts_whole_percents_and_ends_once_followed() {
    let w = upsert(copy_note("lake-2", &CopyState::Syncing(0.2), false));
    let p = w.progress.clone().unwrap();
    assert_eq!((p.step, p.steps), (Some(1), Some(100)), "never step 0");
    both_languages(&w);
    let w = upsert(copy_note("lake-2", &CopyState::Syncing(99.97), false));
    assert_eq!(
        w.progress.unwrap().step,
        Some(99),
        "never 100 while written"
    );
    assert!(copy_note("lake-2", &CopyState::UpToDate, false).is_none());
    assert_eq!(
        upsert(copy_note("lake-2", &CopyState::UpToDate, true)).state,
        NotificationState::Done
    );
    for end in [CopyState::Removed, CopyState::DiskLost("Failed".into())] {
        assert!(copy_note("lake-2", &end, false).is_none());
        assert_eq!(
            upsert(copy_note("lake-2", &end, true)).state,
            NotificationState::Failed
        );
    }
    assert!(copy_note("lake-2", &CopyState::Other, true).is_none());
}

#[test]
fn a_move_counts_its_steps_and_its_end_says_what_is_left() {
    let mut m = MoveFacts {
        id: "01abc".into(),
        pool: "pool-1".into(),
        state: "replicating".into(),
        progress: Some("12 of 40 buckets equal".into()),
        error: Some("timeout".into()),
    };
    let w = upsert(move_note(&m, false));
    assert_eq!(w.key.as_str(), "core:lake:move:01abc");
    assert_eq!(w.progress.clone().unwrap().step, Some(2));
    let detail = w.detail.clone().unwrap();
    assert!(detail.es.contains("12 of 40") && detail.es.contains("Último error: timeout"));
    assert!(detail.en.contains("Last error: timeout"));
    both_languages(&w);
    m.state = "frozen".into();
    assert_eq!(upsert(move_note(&m, false)).progress.unwrap().step, Some(3));
    for (state, end) in [
        ("switched", NotificationState::Done),
        ("done", NotificationState::Done),
        ("aborted", NotificationState::Notice),
    ] {
        m.state = state.into();
        assert!(
            move_note(&m, false).is_none(),
            "{state}: an old move is silent"
        );
        assert_eq!(upsert(move_note(&m, true)).state, end, "{state}");
    }
}

#[test]
fn pools_added_and_taken_out() {
    let w = upsert(pool_add_note(
        "pool-2",
        Some("not approved: n1"),
        false,
        false,
    ));
    assert_eq!(w.state, NotificationState::Running);
    assert!(w.facts.iter().any(|f| f.value == "not approved: n1"));
    both_languages(&w);
    assert!(pool_add_note("pool-2", None, true, false).is_none());
    assert_eq!(
        upsert(pool_add_note("pool-2", None, true, true)).state,
        NotificationState::Done
    );
    let moving = PoolOutStep::Moving {
        objects: 10,
        bytes: 3 * 1024 * 1024,
        failed: 0,
    };
    let w = upsert(pool_out_note("pool-2", &moving, false));
    assert_eq!(w.progress.unwrap().step, Some(1));
    assert!(w.facts.iter().any(|f| f.value == "3.0 MiB"));
    assert!(!w.facts.iter().any(|f| f.label.en == "Objects not moved"));
    assert_eq!(
        upsert(pool_out_note("pool-2", &PoolOutStep::Complete, false))
            .progress
            .unwrap()
            .step,
        Some(2)
    );
    assert_eq!(
        upsert(pool_out_note("pool-2", &PoolOutStep::Failed, false)).state,
        NotificationState::Failed
    );
    for end in [PoolOutStep::Left, PoolOutStep::Canceled] {
        assert!(pool_out_note("pool-2", &end, false).is_none());
        assert!(pool_out_note("pool-2", &end, true).is_some());
    }
    assert!(pool_out_note("pool-2", &PoolOutStep::Unknown, true).is_none());
}

#[test]
fn a_rebalance_runs_then_ends_finished_or_stopped() {
    let mut r = RebalanceFacts {
        running: true,
        stopped: false,
        objects: 5,
        bytes: 2048,
    };
    let w = upsert(rebalance_note(&r, false));
    assert_eq!(w.key.as_str(), "core:lake:rebalance");
    assert_eq!(w.state, NotificationState::Running);
    both_languages(&w);
    r.running = false;
    assert!(rebalance_note(&r, false).is_none());
    let done = upsert(rebalance_note(&r, true));
    r.stopped = true;
    let stopped = upsert(rebalance_note(&r, true));
    assert_eq!(done.state, NotificationState::Done);
    assert_ne!(done.title, stopped.title);
}

#[test]
fn a_key_takes_any_name() {
    assert_eq!(
        lake_key("drbd-sync", Some("lake 2/ü")).as_str(),
        "core:lake:drbd-sync:lake_2__"
    );
    assert_eq!(human_bytes(512), "512 B");
    assert_eq!(human_bytes(1536), "1.5 KiB");
}
