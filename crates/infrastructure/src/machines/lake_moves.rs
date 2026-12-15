//! The lake's moves into pools in Postgres (`lake_moves`, core decision
//! 0110): one row per move asked; at most one not aborted. With them, the
//! pools leaving the lake afterwards (`lake_pool_handovers`): at most one
//! not settled.

use std::time::SystemTime;

use async_trait::async_trait;
use auth_gateway::{HandoverState, LakeMove, LakeMoves, MoveState, PoolHandover};
use chrono::{DateTime, Utc};
use domain::{AdminId, RepositoryError};
use sqlx::postgres::{PgPool, PgRow};
use sqlx::Row;

use super::backend;

/// A Postgres-backed [`LakeMoves`].
#[derive(Debug, Clone)]
pub struct PgLakeMoves {
    pool: PgPool,
}

impl PgLakeMoves {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn one(&self, filter: &str) -> Result<Option<LakeMove>, RepositoryError> {
        let sql = format!(
            "SELECT id::text AS id, pool, state, started_at, updated_at, frozen_at, \
             switched_at, error, progress FROM lake_moves {filter} \
             ORDER BY started_at DESC LIMIT 1"
        );
        let row = sqlx::query(&sql)
            .fetch_optional(&self.pool)
            .await
            .map_err(backend)?;
        row.as_ref().map(read).transpose()
    }
}

fn read(row: &PgRow) -> Result<LakeMove, RepositoryError> {
    let at = |column: &str| {
        let at: Option<DateTime<Utc>> = row.try_get(column).map_err(backend)?;
        Ok::<_, RepositoryError>(at.map(SystemTime::from))
    };
    let state: String = row.try_get("state").map_err(backend)?;
    let state = MoveState::parse(&state)
        .ok_or_else(|| RepositoryError::Backend(format!("lake_moves: state {state}")))?;
    Ok(LakeMove {
        id: row.try_get("id").map_err(backend)?,
        pool: row.try_get("pool").map_err(backend)?,
        state,
        started_at: at("started_at")?.unwrap_or(SystemTime::UNIX_EPOCH),
        updated_at: at("updated_at")?.unwrap_or(SystemTime::UNIX_EPOCH),
        frozen_at: at("frozen_at")?,
        switched_at: at("switched_at")?,
        error: row.try_get("error").map_err(backend)?,
        progress: row.try_get("progress").map_err(backend)?,
    })
}

fn read_handover(row: &PgRow) -> Result<PoolHandover, RepositoryError> {
    let at = |column: &str| {
        let at: DateTime<Utc> = row.try_get(column).map_err(backend)?;
        Ok::<_, RepositoryError>(SystemTime::from(at))
    };
    let state: String = row.try_get("state").map_err(backend)?;
    let state = HandoverState::parse(&state)
        .ok_or_else(|| RepositoryError::Backend(format!("lake_pool_handovers: state {state}")))?;
    Ok(PoolHandover {
        pool: row.try_get("pool").map_err(backend)?,
        state,
        paused_at: at("paused_at")?,
        updated_at: at("updated_at")?,
        settle: row.try_get("settle").map_err(backend)?,
        error: row.try_get("error").map_err(backend)?,
    })
}

#[async_trait]
impl LakeMoves for PgLakeMoves {
    async fn latest(&self) -> Result<Option<LakeMove>, RepositoryError> {
        self.one("WHERE state <> 'aborted'").await
    }

    async fn newest(&self) -> Result<Option<LakeMove>, RepositoryError> {
        self.one("").await
    }

    async fn start(
        &self,
        pool: &str,
        by: &AdminId,
        at: SystemTime,
    ) -> Result<Option<LakeMove>, RepositoryError> {
        let at = DateTime::<Utc>::from(at);
        let row = sqlx::query(
            "INSERT INTO lake_moves (pool, state, started_by, started_at, updated_at) \
             VALUES ($1, 'planned', $2::uuid, $3, $3) ON CONFLICT DO NOTHING \
             RETURNING id::text AS id, pool, state, started_at, updated_at, frozen_at, \
             switched_at, error, progress",
        )
        .bind(pool)
        .bind(by.as_str())
        .bind(at)
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?;
        row.as_ref().map(read).transpose()
    }

    async fn save(&self, m: &LakeMove, from: MoveState) -> Result<bool, RepositoryError> {
        let at = |t: Option<SystemTime>| t.map(DateTime::<Utc>::from);
        let changed = sqlx::query(
            "UPDATE lake_moves SET state = $2, updated_at = $3, frozen_at = $4, \
             switched_at = $5, error = $6, progress = $7 \
             WHERE id = $1::uuid AND state = $8",
        )
        .bind(&m.id)
        .bind(m.state.as_str())
        .bind(DateTime::<Utc>::from(m.updated_at))
        .bind(at(m.frozen_at))
        .bind(at(m.switched_at))
        .bind(&m.error)
        .bind(&m.progress)
        .bind(from.as_str())
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        Ok(changed.rows_affected() == 1)
    }

    async fn handover(&self) -> Result<Option<PoolHandover>, RepositoryError> {
        let row = sqlx::query(
            "SELECT pool, state, paused_at, updated_at, settle, error \
             FROM lake_pool_handovers WHERE state <> 'settled'",
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?;
        row.as_ref().map(read_handover).transpose()
    }

    async fn start_handover(&self, pool: &str, at: SystemTime) -> Result<bool, RepositoryError> {
        let done = sqlx::query(
            "INSERT INTO lake_pool_handovers (pool, state, paused_at, updated_at) \
             VALUES ($1, 'pausing', $2, $2) ON CONFLICT DO NOTHING",
        )
        .bind(pool)
        .bind(DateTime::<Utc>::from(at))
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        Ok(done.rows_affected() == 1)
    }

    async fn save_handover(
        &self,
        h: &PoolHandover,
        from: HandoverState,
    ) -> Result<bool, RepositoryError> {
        let changed = sqlx::query(
            "UPDATE lake_pool_handovers SET state = $2, updated_at = $3, settle = $4, \
             error = $5 WHERE pool = $1 AND state = $6",
        )
        .bind(&h.pool)
        .bind(h.state.as_str())
        .bind(DateTime::<Utc>::from(h.updated_at))
        .bind(&h.settle)
        .bind(&h.error)
        .bind(from.as_str())
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        Ok(changed.rows_affected() == 1)
    }
}
