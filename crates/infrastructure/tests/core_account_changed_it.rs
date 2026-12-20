//! `core.account.changed` (quality decision 0112): creating an account, or
//! changing its e-mail, stores one event of the core's topic in the same
//! transaction, naming the account by its id alone; a change of anything
//! else, or a creation rolled back, stores none. Needs Docker.

use serde_json::{json, Value};
use sqlx::PgPool;

async fn events(pool: &PgPool) -> Vec<(String, i32, String, Value)> {
    sqlx::query_as(
        "SELECT topic, version, publisher, data FROM module_events
          WHERE topic = 'core.account.changed' ORDER BY seq",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

const CREATE: &str =
    "INSERT INTO admin_users (email, password_hash, role) VALUES ($1, 'x', 'user') RETURNING id::text";

#[tokio::test]
async fn a_created_account_and_a_changed_email_publish_the_id() {
    let db = testkit::spawn_test_db().await;
    let pool = db.pool.clone();

    let mut tx = pool.begin().await.unwrap();
    let _: String = sqlx::query_scalar(CREATE)
        .bind("gone@example.com")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert!(events(&pool).await.is_empty(), "rolled back");

    let ana: String = sqlx::query_scalar(CREATE)
        .bind("ana@example.com")
        .fetch_one(&pool)
        .await
        .unwrap();
    let created = json!({ "account": ana });
    assert_eq!(
        events(&pool).await,
        [(
            "core.account.changed".to_owned(),
            1,
            "core".to_owned(),
            created.clone()
        )]
    );

    for sql in [
        "UPDATE admin_users SET display_name = 'Ana' WHERE id = $1::uuid",
        "UPDATE admin_users SET email = email WHERE id = $1::uuid",
    ] {
        sqlx::query(sql).bind(&ana).execute(&pool).await.unwrap();
    }
    assert_eq!(events(&pool).await.len(), 1, "nothing but the e-mail");

    sqlx::query("UPDATE admin_users SET email = 'ana.b@example.com' WHERE id = $1::uuid")
        .bind(&ana)
        .execute(&pool)
        .await
        .unwrap();
    let stored = events(&pool).await;
    assert_eq!(stored.len(), 2);
    assert_eq!(stored[1].3, created);
    assert!(stored
        .iter()
        .all(|e| !e.3.to_string().contains("example.com")));
}
