//! The lake's pool plans in Postgres (`lake_pool_plans`, the load test of
//! 2026-12-09, finding 8): one row per pool added beside the lake's first,
//! in the order made; formed once, for good.

use std::time::SystemTime;

use async_trait::async_trait;
use auth_gateway::{FormedPool, PoolPlan, PoolPlans};
use domain::AdminId;
use chrono::{DateTime, Utc};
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
            "SELECT name, nodes, formed_at, drives FROM lake_pool_plans ORDER BY position",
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
                Ok(PoolPlan {
                    name: row.try_get("name").map_err(backend)?,
                    nodes: row.try_get("nodes").map_err(backend)?,
                    formed,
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
}
