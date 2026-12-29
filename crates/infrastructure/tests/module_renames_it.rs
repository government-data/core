//! A module's renamed actions and policies (`formerly`): custom policies
//! naming an earlier action name and attachments of an earlier policy name
//! are rewritten to the names now, once. Needs Docker.

use infrastructure::updates_repo::PgMaintenanceStore;
use serde_json::{json, Value};
use sqlx::PgPool;

async fn statements(pool: &PgPool, name: &str) -> Value {
    sqlx::query_scalar("SELECT statements FROM iam_policies WHERE name = $1")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

fn allow(actions: &[&str], resources: &[&str]) -> Value {
    json!({ "effect": "Allow", "actions": actions, "resources": resources })
}

#[tokio::test]
async fn renamed_actions_and_policies_are_rewritten_once() {
    let db = testkit::spawn_test_db().await;
    let pool = db.pool.clone();
    for (name, st) in [
        (
            "owners",
            json!([
                allow(&["quality:ViewOwnAdvisor", "quality:ViewRules"], &["*"]),
                allow(&["quality:ViewOwnRecords", "quality:ViewOwnAdvisor"], &["dataset/a"]),
                { "effect": "Deny", "actions": ["quality:LinkAdvisors"], "resources": ["*"] },
            ]),
        ),
        ("wild", json!([allow(&["quality:*"], &["*"])])),
    ] {
        sqlx::query("INSERT INTO iam_policies (name, statements) VALUES ($1, $2)")
            .bind(name)
            .bind(st)
            .execute(&pool)
            .await
            .unwrap();
    }
    let a = uuid::Uuid::new_v4();
    let b = uuid::Uuid::new_v4();
    for (who, policy) in [
        (a, "quality:Advisor"),
        (b, "quality:Advisor"),
        (b, "quality:Owner"),
    ] {
        sqlx::query(
            "INSERT INTO iam_attachments (principal_kind, principal_id, policy) VALUES ('group', $1, $2)",
        )
        .bind(who)
        .bind(policy)
        .execute(&pool)
        .await
        .unwrap();
    }
    let store = PgMaintenanceStore::new(pool.clone());
    let actions = [
        (
            "quality:ViewOwnAdvisor".to_string(),
            "quality:ViewOwnRecords".to_string(),
        ),
        (
            "quality:LinkAdvisors".to_string(),
            "quality:LinkOwners".to_string(),
        ),
    ];
    let policies = [("quality:Advisor".to_string(), "quality:Owner".to_string())];
    assert_eq!(
        store.rename_permissions(&actions, &policies).await.unwrap(),
        (1, 1)
    );
    assert_eq!(
        statements(&pool, "owners").await,
        json!([
            allow(&["quality:ViewOwnRecords", "quality:ViewRules"], &["*"]),
            allow(&["quality:ViewOwnRecords"], &["dataset/a"]),
            { "effect": "Deny", "actions": ["quality:LinkOwners"], "resources": ["*"] },
        ])
    );
    assert_eq!(
        statements(&pool, "wild").await,
        json!([allow(&["quality:*"], &["*"])])
    );
    let attached: Vec<(uuid::Uuid, String)> =
        sqlx::query_as("SELECT principal_id, policy FROM iam_attachments ORDER BY 1, 2")
            .fetch_all(&pool)
            .await
            .unwrap();
    let mut want = vec![
        (a, "quality:Owner".to_string()),
        (b, "quality:Owner".to_string()),
    ];
    want.sort();
    assert_eq!(attached, want);
    assert_eq!(
        store.rename_permissions(&actions, &policies).await.unwrap(),
        (0, 0)
    );
}
