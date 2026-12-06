//! `core.account.deleted` (decision 0107): deleting an account stores one
//! event of the core's topic in the same transaction, naming the account by
//! its id alone; a deletion rolled back stores none. Needs Docker.

use serde_json::{json, Value};
use sqlx::PgPool;

async fn events(pool: &PgPool) -> Vec<(String, i32, String, Value)> {
    sqlx::query_as(
        "SELECT topic, version, publisher, data FROM module_events
          WHERE topic = 'core.account.deleted' ORDER BY seq",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn account(pool: &PgPool, email: &str) -> String {
    sqlx::query_scalar(
        "INSERT INTO admin_users (email, password_hash, role) VALUES ($1, 'x', 'user')
         RETURNING id::text",
    )
    .bind(email)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_deleted_account_publishes_its_id_once() {
    let db = testkit::spawn_test_db().await;
    let pool = db.pool.clone();
    let ana = account(&pool, "ana@example.com").await;
    let luis = account(&pool, "luis@example.com").await;

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("DELETE FROM admin_users WHERE id = $1::uuid")
        .bind(&luis)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    sqlx::query("DELETE FROM admin_users WHERE id = $1::uuid")
        .bind(&ana)
        .execute(&pool)
        .await
        .unwrap();

    let stored = events(&pool).await;
    assert_eq!(
        stored,
        [(
            "core.account.deleted".to_owned(),
            1,
            "core".to_owned(),
            json!({ "account": ana })
        )]
    );
    assert!(!stored[0].3.to_string().contains("example.com"));
}
