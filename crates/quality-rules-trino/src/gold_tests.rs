use super::*;

#[test]
fn gold_is_partitioned_as_point_3_says_and_read_through_views() {
    let all = install();
    let sql: Vec<&str> = all.iter().map(|s| s.sql.as_str()).collect();
    let summary = sql
        .iter()
        .find(|s| s.contains("\"run_summary\" ("))
        .unwrap();
    assert!(summary.contains("\"run_seq\" BIGINT"));
    assert!(summary.ends_with("WITH (partitioning = ARRAY['dataset'])"));
    let rules = sql
        .iter()
        .find(|s| s.contains("\"rule_results\" ("))
        .unwrap();
    assert!(rules.starts_with(
        "CREATE TABLE IF NOT EXISTS \"lake\".\"quality_gold\".\"rule_results\" \
         (dataset VARCHAR, cut DATE, run_id VARCHAR, \"rule\" VARCHAR"
    ));
    assert!(rules.ends_with("ARRAY['dataset', 'cut', 'run_id'])"));
    let entities = sql.iter().find(|s| s.contains("\"entity_icd\" (")).unwrap();
    assert!(entities.contains("\"entity\" VARCHAR, \"icd\" DOUBLE, \"band\" VARCHAR"));
    assert!(entities.ends_with("ARRAY['dataset', 'cut', 'run_id'])"));
    assert!(sql.iter().any(|s| s.contains("v_entity_icd")));
    assert!(sql
        .iter()
        .any(|s| s.contains("\"job_counts\" (dataset VARCHAR, run VARCHAR")));
    let views: Vec<&&str> = sql.iter().filter(|s| s.contains("VIEW")).collect();
    assert_eq!(views.len(), 2 + DETAILS.len() + 3 + 1);
    let (definer, views): (Vec<&&str>, Vec<&&str>) = views
        .into_iter()
        .partition(|v| v.contains("SECURITY DEFINER"));
    assert_eq!(definer.len(), 3, "the entities' aggregates only");
    assert!(definer.iter().all(|v| v.contains("GROUP BY")));
    for v in views {
        assert!(v.contains("SECURITY INVOKER"));
        assert!(!v.contains("USING"), "{v}");
    }
    assert!(sql
        .iter()
        .any(|s| s.contains("WITH (partitioning = ARRAY['job_id'])")));
    assert!(sql.iter().any(|s| s
        .ends_with("\"chart_conformity_by_rule\" ADD COLUMN IF NOT EXISTS \"rule_text\" VARCHAR")));
    assert!(sql
        .iter()
        .all(|s| !s.contains("DROP") && !s.contains("MERGE")));
}
