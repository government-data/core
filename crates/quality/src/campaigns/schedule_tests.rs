use super::*;

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
}

/// `d` December 2026 at `h`:`m` in Bogotá (UTC−5), in UTC.
fn bogota(d: u32, h: u32, m: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, d, h + 5, m, 0).unwrap()
}

fn keys(due: &[Due]) -> Vec<&str> {
    due.iter().map(|d| d.key.as_str()).collect()
}

#[test]
fn nothing_before_the_start_and_after_the_end() {
    let s = Schedule::default();
    let approved = bogota(1, 0, 0);
    assert!(s
        .due(day(2), day(20), approved, bogota(2, 7, 59))
        .is_empty());
    assert_eq!(
        keys(&s.due(day(2), day(20), approved, bogota(2, 8, 0))),
        ["start"]
    );
    assert!(s
        .due(day(2), day(20), approved, bogota(21, 0, 1))
        .is_empty());
}

#[test]
fn weekly_on_monday_by_default() {
    // 2026-12-02 is a Wednesday: the Mondays after it are the 7th and 14th.
    let s = Schedule::default();
    let approved = bogota(1, 0, 0);
    let due = |now| s.due(day(2), day(20), approved, now);
    assert_eq!(keys(&due(bogota(7, 7, 0))), ["start"]);
    assert_eq!(
        keys(&due(bogota(7, 8, 5))),
        ["start", "scheduled:2026-12-07"]
    );
    assert_eq!(
        keys(&due(bogota(8, 7, 0))),
        ["start", "scheduled:2026-12-07"]
    );
    assert_eq!(keys(&due(bogota(9, 8, 0))), ["start"], "stale after a day");
    assert_eq!(
        keys(&due(bogota(14, 9, 0))),
        ["start", "scheduled:2026-12-14"]
    );
}

#[test]
fn every_two_weeks_on_friday_daily_and_once() {
    let mut s = Schedule {
        weeks: 2,
        weekday: 5,
        ..Schedule::default()
    };
    let approved = bogota(1, 0, 0);
    // The Fridays from the 2nd: the 4th, then every two weeks (18th).
    assert!(s.is_digest_day(day(4), day(2), day(31)));
    assert!(!s.is_digest_day(day(11), day(2), day(31)));
    assert!(s.is_digest_day(day(18), day(2), day(31)));
    s.every = Every::Daily;
    assert!(s.is_digest_day(day(3), day(2), day(31)));
    assert!(
        !s.is_digest_day(day(2), day(2), day(31)),
        "the start is its own"
    );
    s.every = Every::Once;
    assert_eq!(
        keys(&s.due(day(2), day(31), approved, bogota(18, 9, 0))),
        ["start"]
    );
}

#[test]
fn the_reminder_replaces_that_days_digest() {
    let s = Schedule {
        every: Every::Daily,
        reminder_days: Some(3),
        ..Schedule::default()
    };
    let approved = bogota(1, 0, 0);
    let due = s.due(day(2), day(20), approved, bogota(17, 8, 30));
    assert_eq!(keys(&due), ["start", "reminder"]);
    assert_eq!(due[1].occasion, Occasion::Reminder);
}

#[test]
fn what_fell_before_the_approval_is_not_sent() {
    let s = Schedule {
        every: Every::Daily,
        ..Schedule::default()
    };
    let approved = bogota(5, 10, 0);
    assert_eq!(
        keys(&s.due(day(2), day(20), approved, bogota(5, 10, 1))),
        ["start"]
    );
    assert_eq!(
        keys(&s.due(day(2), day(20), approved, bogota(6, 8, 1))),
        ["start", "scheduled:2026-12-06"]
    );
}

#[test]
fn an_occasion_reads_back_and_a_cut_has_its_key() {
    for o in [
        Occasion::Start,
        Occasion::Scheduled,
        Occasion::Cut,
        Occasion::Reminder,
    ] {
        assert_eq!(Occasion::parse(o.as_str()), Some(o));
    }
    assert_eq!(cut_key(day(31)), "cut:2026-12-31");
}
