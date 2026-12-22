//! The lake's data buckets and the modules' claims on them in Postgres
//! (`lake_data_buckets`, `lake_data_bucket_claims`; quality decision 0114,
//! amendment of 2026-12-22).

use std::time::SystemTime;

use async_trait::async_trait;
use auth_gateway::{Claimed, DataBucket, DataClaim, LakeDataBuckets, Unmarked};
use chrono::{DateTime, Utc};
use domain::{AdminId, RepositoryError};
use sqlx::postgres::{PgPool, PgRow};
use sqlx::Row;

use super::backend;

/// A Postgres-backed [`LakeDataBuckets`].
#[derive(Debug, Clone)]
pub struct PgLakeDataBuckets {
    pool: PgPool,
}

impl PgLakeDataBuckets {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

fn claim_of(row: &PgRow) -> Result<DataClaim, RepositoryError> {
    let at: DateTime<Utc> = row.try_get("claimed_at").map_err(backend)?;
    Ok(DataClaim {
        module: row.try_get("module").map_err(backend)?,
        holder: row.try_get("holder").map_err(backend)?,
        bucket: row.try_get("bucket").map_err(backend)?,
        prefix: row.try_get("prefix").map_err(backend)?,
        claimed_at: at.into(),
    })
}

const CLAIMS: &str =
    "SELECT module, holder, bucket, prefix, claimed_at FROM lake_data_bucket_claims";

#[async_trait]
impl LakeDataBuckets for PgLakeDataBuckets {
    async fn marked(&self) -> Result<Vec<DataBucket>, RepositoryError> {
        let rows = sqlx::query(
            "SELECT bucket, marked_by::text AS by, marked_at FROM lake_data_buckets ORDER BY bucket",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;
        rows.iter()
            .map(|row| {
                let at: DateTime<Utc> = row.try_get("marked_at").map_err(backend)?;
                Ok(DataBucket {
                    bucket: row.try_get("bucket").map_err(backend)?,
                    marked_by: row.try_get("by").map_err(backend)?,
                    marked_at: at.into(),
                })
            })
            .collect()
    }

    async fn mark(
        &self,
        bucket: &str,
        by: &AdminId,
        at: SystemTime,
    ) -> Result<bool, RepositoryError> {
        let done = sqlx::query(
            "INSERT INTO lake_data_buckets (bucket, marked_by, marked_at) VALUES ($1, $2::uuid, $3) \
             ON CONFLICT (bucket) DO NOTHING",
        )
        .bind(bucket)
        .bind(by.as_str())
        .bind(DateTime::<Utc>::from(at))
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        Ok(done.rows_affected() > 0)
    }

    async fn unmark(&self, bucket: &str) -> Result<Unmarked, RepositoryError> {
        let mut tx = self.pool.begin().await.map_err(backend)?;
        let held: Option<String> =
            sqlx::query_scalar("SELECT bucket FROM lake_data_buckets WHERE bucket = $1 FOR UPDATE")
                .bind(bucket)
                .fetch_optional(&mut *tx)
                .await
                .map_err(backend)?;
        if held.is_none() {
            return Ok(Unmarked::NotMarked);
        }
        let rows = sqlx::query(&format!(
            "{CLAIMS} WHERE bucket = $1 ORDER BY module, holder"
        ))
        .bind(bucket)
        .fetch_all(&mut *tx)
        .await
        .map_err(backend)?;
        if !rows.is_empty() {
            let claims = rows.iter().map(claim_of).collect::<Result<_, _>>()?;
            return Ok(Unmarked::InUse(claims));
        }
        sqlx::query("DELETE FROM lake_data_buckets WHERE bucket = $1")
            .bind(bucket)
            .execute(&mut *tx)
            .await
            .map_err(backend)?;
        tx.commit().await.map_err(backend)?;
        Ok(Unmarked::Unmarked)
    }

    async fn claims(&self, bucket: Option<&str>) -> Result<Vec<DataClaim>, RepositoryError> {
        let rows = match bucket {
            Some(b) => {
                sqlx::query(&format!(
                    "{CLAIMS} WHERE bucket = $1 ORDER BY module, holder"
                ))
                .bind(b)
                .fetch_all(&self.pool)
                .await
            }
            None => {
                sqlx::query(&format!("{CLAIMS} ORDER BY bucket, module, holder"))
                    .fetch_all(&self.pool)
                    .await
            }
        }
        .map_err(backend)?;
        rows.iter().map(claim_of).collect()
    }

    async fn claim(
        &self,
        module: &str,
        holder: &str,
        bucket: &str,
        prefix: &str,
        at: SystemTime,
    ) -> Result<Claimed, RepositoryError> {
        let mut tx = self.pool.begin().await.map_err(backend)?;
        // Shared: an unmark waits for the claim, and sees it.
        let marked: Option<String> =
            sqlx::query_scalar("SELECT bucket FROM lake_data_buckets WHERE bucket = $1 FOR SHARE")
                .bind(bucket)
                .fetch_optional(&mut *tx)
                .await
                .map_err(backend)?;
        sqlx::query(
            "INSERT INTO lake_data_bucket_claims (module, holder, bucket, prefix, claimed_at) \
             VALUES ($1, $2, $3, $4, $5) \
             ON CONFLICT (module, holder) DO UPDATE \
             SET bucket = EXCLUDED.bucket, prefix = EXCLUDED.prefix, claimed_at = EXCLUDED.claimed_at",
        )
        .bind(module)
        .bind(holder)
        .bind(bucket)
        .bind(prefix)
        .bind(DateTime::<Utc>::from(at))
        .execute(&mut *tx)
        .await
        .map_err(backend)?;
        tx.commit().await.map_err(backend)?;
        Ok(if marked.is_some() {
            Claimed::Claimed
        } else {
            Claimed::NotMarked
        })
    }

    async fn release(&self, module: &str, holder: &str) -> Result<bool, RepositoryError> {
        let done =
            sqlx::query("DELETE FROM lake_data_bucket_claims WHERE module = $1 AND holder = $2")
                .bind(module)
                .bind(holder)
                .execute(&self.pool)
                .await
                .map_err(backend)?;
        Ok(done.rows_affected() > 0)
    }
}
