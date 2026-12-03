//! Custom policies that name the retired `admin:ManageLicense` (decision
//! 0074, step 3b): migration 0021 takes the name out of every policy, run
//! as the tables' owner on the schema it was written for, the one before
//! it, whose row-level security it lifts and puts back. Needs Docker.

use std::borrow::Cow;

use serde_json::{json, Value};
use sqlx::PgPool;

const MIGRATION: &str = include_str!("../migrations/0021_iam_retire_manage_license.sql");

/// The owner's pool on a database migrated up to the one before 0021.
async fn before_0021(db: &testkit::TestDb) -> PgPool {
    for sql in [
        "CREATE ROLE policies_owner LOGIN PASSWORD 'owner' NOSUPERUSER NOBYPASSRLS",
        "CREATE DATABASE retired OWNER policies_owner",
    ] {
        sqlx::query(sql).execute(&db.pool).await.expect(sql);
    }
    let superuser = db
        .pool
        .connect_options()
        .as_ref()
        .clone()
        .database("retired");
    let su = PgPool::connect_with(superuser.clone()).await.unwrap();
    sqlx::query("CREATE EXTENSION IF NOT EXISTS pgcrypto")
        .execute(&su)
        .await
        .unwrap();
    let owner = PgPool::connect_with(superuser.username("policies_owner").password("owner"))
        .await
        .unwrap();
    let before = sqlx::migrate::Migrator {
        migrations: Cow::Owned(
            infrastructure::MIGRATOR
                .iter()
                .take_while(|m| m.version < 21)
                .cloned()
                .collect(),
        ),
        ..sqlx::migrate::Migrator::DEFAULT
    };
    before.run(&owner).await.unwrap();
    owner
}

async fn insert(pool: &PgPool, name: &str, statements: Value) {
    sqlx::query("INSERT INTO iam_policies (name, statements) VALUES ($1, $2)")
        .bind(name)
        .bind(statements)
        .execute(pool)
        .await
        .unwrap();
}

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
async fn the_retired_action_leaves_the_policies() {
    let db = testkit::spawn_test_db().await;
    let owner = before_0021(&db).await;
    let ops = json!([
        allow(&["admin:ViewAudit", "admin:ManageLicense"], &["*"]),
        allow(&["admin:ManageLicense"], &["*"]),
        allow(&["quality:ViewRules"], &["catalog/*"]),
    ]);
    insert(&owner, "ops", ops).await;
    let untouched = json!([allow(&["admin:*"], &["*"])]);
    insert(&owner, "admins", untouched.clone()).await;

    for _ in 0..2 {
        sqlx::raw_sql(MIGRATION).execute(&owner).await.unwrap();
    }

    let kept = json!([
        allow(&["admin:ViewAudit"], &["*"]),
        allow(&["quality:ViewRules"], &["catalog/*"]),
    ]);
    assert_eq!(statements(&owner, "ops").await, kept);
    assert_eq!(statements(&owner, "admins").await, untouched);

    let forced: bool = sqlx::query_scalar(
        "SELECT relforcerowsecurity FROM pg_class WHERE relname = 'iam_policies'",
    )
    .fetch_one(&owner)
    .await
    .unwrap();
    assert!(forced, "row-level security is forced again");
}
