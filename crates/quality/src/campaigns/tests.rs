use super::*;

fn campaign() -> Campaign {
    Campaign {
        name: "  Cierre de diciembre ".into(),
        datasets: vec!["clients".into(), " clients ".into(), "companies".into()],
        rules: RuleScope::Fields {
            fields: vec!["phone".into(), "email".into()],
        },
        advisors: AdvisorScope::All,
        starts_on: NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
        ends_on: NaiveDate::from_ymd_opt(2026, 12, 31).unwrap(),
        goal: Goal::ClosePercent { target: 50.0 },
        schedule: Schedule::default(),
    }
}

#[test]
fn a_campaign_is_trimmed_and_its_lists_deduplicated() {
    let c = campaign().checked().unwrap();
    assert_eq!(c.name, "Cierre de diciembre");
    assert_eq!(c.datasets, ["clients", "companies"]);
    assert_eq!(
        c.rules,
        RuleScope::Fields {
            fields: vec!["email".into(), "phone".into()]
        }
    );
}

#[test]
fn each_field_at_fault_is_named() {
    let bad = |f: fn(&mut Campaign)| {
        let mut c = campaign();
        f(&mut c);
        c.checked().unwrap_err().0
    };
    assert_eq!(bad(|c| c.name = " ".into()), "name");
    assert_eq!(bad(|c| c.datasets.clear()), "datasets");
    assert_eq!(
        bad(|c| c.rules = RuleScope::Dimensions {
            dimensions: vec!["beauty".into()]
        }),
        "rules"
    );
    assert_eq!(
        bad(|c| c.advisors = AdvisorScope::List { advisors: vec![] }),
        "advisors"
    );
    assert_eq!(
        bad(|c| c.ends_on = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap()),
        "ends_on"
    );
    assert_eq!(
        bad(|c| c.goal = Goal::ScoreAtLeast { target: 101.0 }),
        "goal"
    );
    assert_eq!(bad(|c| c.goal = Goal::ClosePercent { target: 0.0 }), "goal");
    assert_eq!(bad(|c| c.schedule.time = "25:00".into()), "schedule");
    assert_eq!(bad(|c| c.schedule.weeks = 0), "schedule");
    assert_eq!(bad(|c| c.schedule.reminder_days = Some(30)), "schedule");
}

#[test]
fn it_follows_rules_by_id_field_or_dimension() {
    let mut c = campaign().checked().unwrap();
    assert!(c.follows("R-1", Some("phone"), "validity"));
    assert!(!c.follows("R-2", Some("name"), "validity"));
    assert!(!c.follows("R-3", None, "validity"));
    c.rules = RuleScope::Rules {
        rules: vec!["R-2".into()],
    };
    assert!(c.follows("R-2", Some("name"), "validity"));
    c.rules = RuleScope::Dimensions {
        dimensions: vec!["completeness".into()],
    };
    assert!(c.follows("R-9", None, "completeness"));
    assert!(!c.follows("R-9", None, "validity"));
}

#[test]
fn it_reads_and_writes_as_the_api_shows_it() {
    let json = serde_json::json!({
        "name": "Diciembre",
        "datasets": ["clients"],
        "rules": {"kind": "dimensions", "dimensions": ["completeness"]},
        "advisors": {"kind": "office", "office": "101"},
        "starts_on": "2026-12-01",
        "ends_on": "2026-12-31",
        "goal": {"kind": "score_at_least", "target": 95},
        "schedule": {"every": "weekly", "time": "08:00"}
    });
    let c: Campaign = serde_json::from_value(json).unwrap();
    assert_eq!(c.schedule, Schedule::default());
    assert_eq!(c.goal.kind(), "score_at_least");
    assert!(c.checked().is_ok());
}
