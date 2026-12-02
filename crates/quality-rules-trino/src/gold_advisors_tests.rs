use super::*;
use crate::gold_findings::{previous_findings, run_findings};
use quality_rules_sql::Cut;

const CLIENTS: &str = "dataset: clients
source: clients
key: [Doc]
fields:
  Doc: { column: doc, type: text }
  Office: { column: office, type: text, roles: [dimension] }
  Advisor: { column: advisor, type: text, roles: [dimension, advisor] }
";

const ADVISORS: &str = "dataset: advisors
source: advisors
key: [Code]
fields:
  Code: { column: code, type: text }
  Office: { column: office, type: text, roles: [advisor_office] }
  Mail: { column: mail, type: text, roles: [advisor_email] }
";

fn run(cut: &Cut) -> Run<'_> {
    Run {
        dataset: "clients",
        cut,
        run_id: "r2",
        run_seq: 7,
    }
}

#[test]
fn the_advisor_is_its_place_among_the_dimensions() {
    let m = Mapping::parse(CLIENTS).unwrap();
    assert_eq!(advisor_field(&m), Some((&"Advisor".to_string(), 1)));
    let a = Mapping::parse(ADVISORS).unwrap();
    assert_eq!(advisor_field(&a), None);
}

#[test]
fn a_dataset_without_an_advisor_gets_no_advisor_rows() {
    let cut = Cut::parse("2026-10-31").unwrap();
    let r = run(&cut);
    let a = Mapping::parse(ADVISORS).unwrap();
    let now = run_findings(&r).unwrap();
    let f = AdvisorFindings {
        current: now.relations(),
        previous: None,
    };
    assert!(advisor_score(&r, &a, "r2", f).unwrap().is_none());
    assert!(advisor_fields(&r, &a, "r2", &[], now.relations())
        .unwrap()
        .is_none());
    assert!(advisor_timeline(&r, &a).unwrap().is_none());
    let m = Mapping::parse(CLIENTS).unwrap();
    assert!(advisor_offices("s", &m).unwrap().is_none());
}

#[test]
fn the_score_is_the_mean_record_icd_of_the_active_clients() {
    let cut = Cut::parse("2026-10-31").unwrap();
    let r = run(&cut);
    let m = Mapping::parse(CLIENTS).unwrap();
    let now = run_findings(&r).unwrap();
    let before = previous_findings("clients", &Cut::parse("2026-09-30").unwrap()).unwrap();
    let f = AdvisorFindings {
        current: now.relations(),
        previous: Some(before.relations()),
    };
    let s = advisor_score(&r, &m, "r2", f).unwrap().unwrap().sql;
    assert!(s.contains("COALESCE(element_at(s.g, 1), '') AS advisor"));
    assert!(s.contains("avg(s.icd) FILTER (WHERE s.act) AS icd"));
    assert!(s.contains("WHERE s.job_id = 'r2' GROUP BY 1"));
    assert!(s.contains("round(100 * CAST(s.icd AS DECIMAL(38, 18)), 2)"));
    assert!(s.contains("fg.dimension = 'Advisor'"), "{s}");
    assert!(s.contains("pg.dimension = 'Advisor'"));
    assert!(s.contains("count(*) FILTER (WHERE c.record IS NULL) AS closed"));
    assert!(s.contains("COALESCE(sg.days, sd.days, 30)"));
    assert!(s.contains("dimension = 'Advisor' GROUP BY grp"));
    assert!(s.contains("< 80 THEN 'red'"));
    assert!(s.contains("< 95 THEN 'amber' ELSE 'green'"));
    let first = AdvisorFindings {
        current: now.relations(),
        previous: None,
    };
    let s = advisor_score(&r, &m, "r2", first).unwrap().unwrap().sql;
    assert!(s.contains("CAST(0 AS BIGINT) AS closed WHERE false"));
    assert!(!s.contains('?'));
}

#[test]
fn the_fields_name_each_rule_its_field_and_its_text() {
    let cut = Cut::parse("2026-10-31").unwrap();
    let r = run(&cut);
    let m = Mapping::parse(CLIENTS).unwrap();
    let now = run_findings(&r).unwrap();
    let s = advisor_fields(&r, &m, "r2", &[], now.relations())
        .unwrap()
        .unwrap()
        .sql;
    assert!(s.contains("CAST(ARRAY[] AS ARRAY(VARCHAR))"));
    assert!(s.contains("CROSS JOIN UNNEST(s.r) WITH ORDINALITY AS o (v, i)"));
    assert!(s.contains("sum(f.priority) AS priority"));
    assert!(s.contains("FULL JOIN fo ON"));
    assert!(s.contains("WHERE dataset = 'clients' AND cut = DATE '2026-10-31' AND run_id = 'r2'"));
    assert!(s.contains("CAST(NULL AS VARCHAR) AS text WHERE false"));
}

#[test]
fn the_timeline_reads_this_run_and_the_earlier_current_runs() {
    let cut = Cut::parse("2026-10-31").unwrap();
    let m = Mapping::parse(CLIENTS).unwrap();
    let s = advisor_timeline(&run(&cut), &m).unwrap().unwrap().sql;
    assert!(s.contains("s.records IS NOT NULL ORDER BY s.cut DESC LIMIT 11"));
    assert!(s.contains("\"chart_advisor_score\" WHERE dataset = 'clients' AND cut = DATE"));
}

#[test]
fn the_offices_come_from_the_advisors_key_and_office() {
    let a = Mapping::parse(ADVISORS).unwrap();
    let s = advisor_offices("silver_rel", &a).unwrap().unwrap().sql;
    assert!(s.contains("NULLIF(trim(BOTH ' ' FROM CAST(\"Code\" AS VARCHAR)), '') AS advisor"));
    assert!(s.contains("CAST(\"Office\" AS VARCHAR)), '') AS office FROM silver_rel"));
    assert!(s.ends_with("WHERE a.advisor IS NOT NULL GROUP BY a.advisor"));
}
