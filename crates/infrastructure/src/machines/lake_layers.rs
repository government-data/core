//! The layers buckets and their query-engine keys in Postgres (columns of
//! `lake_data_buckets`, migration 0060; quality decision 0114, layers per
//! bucket): the key made here from the operating system's CSPRNG when the
//! bucket is marked, its secret sealed with the settings' key
//! ([`SecretBox`]), never logged.

use std::time::SystemTime;

use async_trait::async_trait;
use auth_gateway::{LakeLayersStore, LakeRootKeys, LayersBucket, LayersMarked};
use chrono::{DateTime, Utc};
use domain::{AdminId, RepositoryError};
use ring::rand::{SecureRandom, SystemRandom};
use sqlx::postgres::PgPool;
use sqlx::Row;

use super::backend;
use crate::SecretBox;

/// A Postgres-backed [`LakeLayersStore`].
#[derive(Clone)]
pub struct PgLakeLayers {
    pool: PgPool,
    sealer: SecretBox,
    rng: SystemRandom,
}

impl std::fmt::Debug for PgLakeLayers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PgLakeLayers").finish_non_exhaustive()
    }
}

impl PgLakeLayers {
    pub fn new(pool: PgPool, sealer: SecretBox) -> Self {
        Self {
            pool,
            sealer,
            rng: SystemRandom::new(),
        }
    }

    fn random_hex(&self, bytes: usize) -> Result<String, RepositoryError> {
        let mut buf = vec![0u8; bytes];
        self.rng
            .fill(&mut buf)
            .map_err(|_| RepositoryError::Backend("no randomness".into()))?;
        Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
    }

    /// A new pair: `qde` and 16 hex digits, a secret of 40 hex digits.
    fn made(&self) -> Result<LakeRootKeys, RepositoryError> {
        Ok(LakeRootKeys {
            access_key: format!("qde{}", self.random_hex(8)?),
            secret_key: self.random_hex(20)?,
        })
    }
}

#[async_trait]
impl LakeLayersStore for PgLakeLayers {
    async fn layers(&self) -> Result<Vec<LayersBucket>, RepositoryError> {
        let rows = sqlx::query(
            "SELECT bucket, engine_revision, layers_by::text AS by, layers_at \
             FROM lake_data_buckets WHERE layers_at IS NOT NULL ORDER BY bucket",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;
        rows.iter()
            .map(|row| {
                let at: DateTime<Utc> = row.try_get("layers_at").map_err(backend)?;
                Ok(LayersBucket {
                    bucket: row.try_get("bucket").map_err(backend)?,
                    revision: row.try_get("engine_revision").map_err(backend)?,
                    by: row.try_get("by").map_err(backend)?,
                    at: at.into(),
                })
            })
            .collect()
    }

    async fn mark(
        &self,
        bucket: &str,
        by: &AdminId,
        at: SystemTime,
    ) -> Result<LayersMarked, RepositoryError> {
        let keys = self.made()?;
        let sealed = self
            .sealer
            .encrypt(&keys.secret_key)
            .map_err(RepositoryError::Backend)?;
        let done = sqlx::query(
            "UPDATE lake_data_buckets SET layers_by = $2::uuid, layers_at = $3, \
               engine_access_key = $4, engine_secret_key = $5, engine_revision = engine_revision + 1 \
             WHERE bucket = $1 AND layers_at IS NULL",
        )
        .bind(bucket)
        .bind(by.as_str())
        .bind(DateTime::<Utc>::from(at))
        .bind(&keys.access_key)
        .bind(&sealed)
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        if done.rows_affected() > 0 {
            return Ok(LayersMarked::Marked);
        }
        let marked: Option<bool> = sqlx::query_scalar(
            "SELECT layers_at IS NOT NULL FROM lake_data_buckets WHERE bucket = $1",
        )
        .bind(bucket)
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?;
        Ok(match marked {
            Some(true) => LayersMarked::Already,
            _ => LayersMarked::NotMarked,
        })
    }

    async fn keys(&self, bucket: &str) -> Result<Option<(LakeRootKeys, i64)>, RepositoryError> {
        let row = sqlx::query(
            "SELECT engine_access_key, engine_secret_key, engine_revision FROM lake_data_buckets \
             WHERE bucket = $1 AND layers_at IS NOT NULL",
        )
        .bind(bucket)
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?;
        let Some(row) = row else { return Ok(None) };
        let sealed: String = row.try_get("engine_secret_key").map_err(backend)?;
        let keys = LakeRootKeys {
            access_key: row.try_get("engine_access_key").map_err(backend)?,
            secret_key: self
                .sealer
                .decrypt(&sealed)
                .map_err(RepositoryError::Backend)?,
        };
        Ok(Some((
            keys,
            row.try_get("engine_revision").map_err(backend)?,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_engine_key_is_of_the_form_rustfs_takes_and_random() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://unused@127.0.0.1/unused")
            .unwrap();
        let store = PgLakeLayers::new(pool, SecretBox::from_key(&[7; 32]).unwrap());
        let (a, b) = (store.made().unwrap(), store.made().unwrap());
        assert_ne!(a, b);
        assert!(a.access_key.starts_with("qde") && a.access_key.len() == 19);
        assert_eq!(a.secret_key.len(), 40);
    }
}
