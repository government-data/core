//! The lake's pool plans in Postgres (`lake_pool_plans`, the load test of
//! 2026-12-09, finding 8): one row per pool added beside the lake's first,
//! in the order made; formed once, and removed once its decommission is
//! complete (core decision 0108), each for good.

use std::time::SystemTime;

use async_trait::async_trait;
use auth_gateway::{FormedPool, PoolPlan, PoolPlans};
use chrono::{DateTime, Utc};
use domain::AdminId;
use domain::RepositoryError;
use sqlx::postgres::PgPool;
use sqlx::Row;

use super::backend;

/// A Postgres-backed [`PoolPlans`].
#[derive(Debug, Clone)]
pub struct PgPoolPlans {
    pool: PgPool,
}

impl PgPoolPlans {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl PoolPlans for PgPoolPlans {
    async fn all(&self) -> Result<Vec<PoolPlan>, RepositoryError> {
        let rows = sqlx::query(
            "SELECT name, nodes, formed_at, drives, decommission_started_at, removed_at \
             FROM lake_pool_plans ORDER BY position",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;
        rows.iter()
            .map(|row| {
                let formed_at: Option<DateTime<Utc>> = row.try_get("formed_at").map_err(backend)?;
                let drives: Option<i32> = row.try_get("drives").map_err(backend)?;
                let formed = match (formed_at, drives.and_then(|d| u16::try_from(d).ok())) {
                    (Some(at), Some(drives)) => Some(FormedPool {
                        at: at.into(),
                        drives,
                    }),
                    _ => None,
                };
                let at = |column: &str| {
                    let at: Option<DateTime<Utc>> = row.try_get(column).map_err(backend)?;
                    Ok::<_, RepositoryError>(at.map(SystemTime::from))
                };
                Ok(PoolPlan {
                    name: row.try_get("name").map_err(backend)?,
                    nodes: row.try_get("nodes").map_err(backend)?,
                    formed,
                    decommissioning: at("decommission_started_at")?,
                    removed: at("removed_at")?,
                })
            })
            .collect()
    }

    async fn define(
        &self,
        name: &str,
        nodes: &[String],
        by: &AdminId,
        at: SystemTime,
    ) -> Result<bool, RepositoryError> {
        let made = sqlx::query(
            "INSERT INTO lake_pool_plans (name, nodes, defined_by, defined_at) \
             VALUES ($1, $2, $3::uuid, $4) ON CONFLICT (name) DO NOTHING",
        )
        .bind(name)
        .bind(nodes)
        .bind(by.as_str())
        .bind(DateTime::<Utc>::from(at))
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        Ok(made.rows_affected() == 1)
    }

    async fn formed(&self, name: &str, drives: u16, at: SystemTime) -> Result<(), RepositoryError> {
        sqlx::query(
            "UPDATE lake_pool_plans SET formed_at = $3, drives = $2 \
             WHERE name = $1 AND formed_at IS NULL",
        )
        .bind(name)
        .bind(i32::from(drives))
        .bind(DateTime::<Utc>::from(at))
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        Ok(())
    }

    async fn decommissioning(
        &self,
        name: &str,
        at: Option<SystemTime>,
    ) -> Result<bool, RepositoryError> {
        let changed = sqlx::query(
            "UPDATE lake_pool_plans SET decommission_started_at = $2 \
             WHERE name = $1 AND formed_at IS NOT NULL AND removed_at IS NULL",
        )
        .bind(name)
        .bind(at.map(DateTime::<Utc>::from))
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        Ok(changed.rows_affected() == 1)
    }

    async fn removed(&self, name: &str, at: SystemTime) -> Result<bool, RepositoryError> {
        let changed = sqlx::query(
            "UPDATE lake_pool_plans SET removed_at = $2 \
             WHERE name = $1 AND formed_at IS NOT NULL AND removed_at IS NULL",
        )
        .bind(name)
        .bind(DateTime::<Utc>::from(at))
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        Ok(changed.rows_affected() == 1)
    }
}
