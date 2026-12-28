//! Postgres adapter for the [`DraftStore`] port, over the `drafts` table
//! (migration 0058). Every call first removes the drafts past their expiry
//! (the caller's on a read, all on a write), so an expired draft is never
//! answered and the table does not keep them.

use std::time::Duration;

use async_trait::async_trait;
use auth_gateway::{Draft, DraftKey, DraftStore};
use domain::{AdminId, RepositoryError};
use sqlx::postgres::PgPool;
use sqlx::Row;

use crate::admin_repo::{backend, from_epoch};

/// A Postgres-backed [`DraftStore`].
#[derive(Debug, Clone)]
pub struct PgDraftStore {
    pool: PgPool,
}

impl PgDraftStore {
    /// Build the store over an existing pool.
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl DraftStore for PgDraftStore {
    async fn put(
        &self,
        account: &AdminId,
        key: &DraftKey,
        body: &serde_json::Value,
        ttl: Duration,
    ) -> Result<(), RepositoryError> {
        self.purge_expired().await?;
        sqlx::query(
            "INSERT INTO drafts (account_id, key, body, updated_at, expires_at) \
             VALUES ($1::uuid, $2, $3::jsonb, now(), now() + make_interval(secs => $4)) \
             ON CONFLICT (account_id, key) DO UPDATE \
             SET body = EXCLUDED.body, updated_at = EXCLUDED.updated_at, \
                 expires_at = EXCLUDED.expires_at",
        )
        .bind(account.as_str())
        .bind(key.as_str())
        .bind(body.to_string())
        .bind(ttl.as_secs_f64())
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        Ok(())
    }

    async fn get(
        &self,
        account: &AdminId,
        key: &DraftKey,
    ) -> Result<Option<Draft>, RepositoryError> {
        sqlx::query("DELETE FROM drafts WHERE account_id = $1::uuid AND expires_at <= now()")
            .bind(account.as_str())
            .execute(&self.pool)
            .await
            .map_err(backend)?;
        let row = sqlx::query(
            "SELECT body::text AS body, \
                    extract(epoch FROM updated_at)::bigint AS updated, \
                    extract(epoch FROM expires_at)::bigint AS expires \
             FROM drafts WHERE account_id = $1::uuid AND key = $2 AND expires_at > now()",
        )
        .bind(account.as_str())
        .bind(key.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?;
        let Some(row) = row else { return Ok(None) };
        let text: String = row.try_get("body").map_err(backend)?;
        let body = serde_json::from_str(&text)
            .map_err(|e| RepositoryError::Backend(format!("draft body: {e}")))?;
        Ok(Some(Draft {
            body,
            updated_at: from_epoch(row.try_get("updated").map_err(backend)?),
            expires_at: from_epoch(row.try_get("expires").map_err(backend)?),
        }))
    }

    async fn delete(&self, account: &AdminId, key: &DraftKey) -> Result<(), RepositoryError> {
        sqlx::query(
            "DELETE FROM drafts WHERE account_id = $1::uuid \
             AND (key = $2 OR expires_at <= now())",
        )
        .bind(account.as_str())
        .bind(key.as_str())
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        Ok(())
    }

    async fn delete_all(&self, account: &AdminId) -> Result<u64, RepositoryError> {
        let done = sqlx::query("DELETE FROM drafts WHERE account_id = $1::uuid")
            .bind(account.as_str())
            .execute(&self.pool)
            .await
            .map_err(backend)?;
        Ok(done.rows_affected())
    }

    async fn purge_expired(&self) -> Result<u64, RepositoryError> {
        let done = sqlx::query("DELETE FROM drafts WHERE expires_at <= now()")
            .execute(&self.pool)
            .await
            .map_err(backend)?;
        Ok(done.rows_affected())
    }
}
