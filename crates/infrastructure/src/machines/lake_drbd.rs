//! The lake's DRBD nodes and its floating address in Postgres
//! (`lake_drbd_nodes`, `lake_drbd_settings`; core decision 0109), with each
//! node's part in an update's rollback point (migration 0053).

use std::time::SystemTime;

use async_trait::async_trait;
use auth_gateway::{DrbdNode, DrbdNodeState, DrbdRollback, LakeDrbdStore, MachineId};
use chrono::{DateTime, Utc};
use domain::RepositoryError;
use sqlx::postgres::PgPool;
use sqlx::Row;

use super::backend;

/// A Postgres-backed [`LakeDrbdStore`].
#[derive(Debug, Clone)]
pub struct PgLakeDrbd {
    pool: PgPool,
}

impl PgLakeDrbd {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

fn machine_uuid(machine: &MachineId) -> Result<uuid::Uuid, RepositoryError> {
    uuid::Uuid::parse_str(machine.as_str())
        .map_err(|_| RepositoryError::Backend(format!("not a machine id: {}", machine.as_str())))
}

#[async_trait]
impl LakeDrbdStore for PgLakeDrbd {
    async fn nodes(&self) -> Result<Vec<DrbdNode>, RepositoryError> {
        let rows = sqlx::query(
            "SELECT machine_id::text AS machine_id, node_id, state, evict, report, reported_at, \
             rollback, rollback_for FROM lake_drbd_nodes ORDER BY node_id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;
        rows.iter()
            .map(|row| {
                let node_id: i16 = row.try_get("node_id").map_err(backend)?;
                let state: String = row.try_get("state").map_err(backend)?;
                let at: Option<DateTime<Utc>> = row.try_get("reported_at").map_err(backend)?;
                let rollback: Option<String> = row.try_get("rollback").map_err(backend)?;
                Ok(DrbdNode {
                    rollback: rollback.as_deref().and_then(DrbdRollback::parse),
                    rollback_for: row.try_get("rollback_for").map_err(backend)?,
                    machine_id: MachineId::new(
                        row.try_get::<String, _>("machine_id").map_err(backend)?,
                    ),
                    node_id: u8::try_from(node_id)
                        .map_err(|_| RepositoryError::Backend("node id out of range".into()))?,
                    state: DrbdNodeState::parse(&state)
                        .ok_or_else(|| RepositoryError::Backend(format!("node state {state}")))?,
                    evict: row.try_get("evict").map_err(backend)?,
                    report: row.try_get("report").map_err(backend)?,
                    reported_at: at.map(SystemTime::from),
                })
            })
            .collect()
    }

    async fn assign(&self, machine: &MachineId, node_id: u8) -> Result<bool, RepositoryError> {
        let made = sqlx::query(
            "INSERT INTO lake_drbd_nodes (machine_id, node_id) VALUES ($1, $2) \
             ON CONFLICT DO NOTHING",
        )
        .bind(machine_uuid(machine)?)
        .bind(i16::from(node_id))
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        Ok(made.rows_affected() == 1)
    }

    async fn report(
        &self,
        machine: &MachineId,
        report: &serde_json::Value,
        at: SystemTime,
    ) -> Result<(), RepositoryError> {
        sqlx::query(
            "UPDATE lake_drbd_nodes SET report = $2, reported_at = $3 WHERE machine_id = $1",
        )
        .bind(machine_uuid(machine)?)
        .bind(report)
        .bind(DateTime::<Utc>::from(at))
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        Ok(())
    }

    async fn set_state(
        &self,
        machine: &MachineId,
        state: DrbdNodeState,
    ) -> Result<bool, RepositoryError> {
        let done = sqlx::query("UPDATE lake_drbd_nodes SET state = $2 WHERE machine_id = $1")
            .bind(machine_uuid(machine)?)
            .bind(state.as_str())
            .execute(&self.pool)
            .await
            .map_err(backend)?;
        Ok(done.rows_affected() == 1)
    }

    async fn set_evict(&self, machine: &MachineId, evict: bool) -> Result<bool, RepositoryError> {
        let done = sqlx::query("UPDATE lake_drbd_nodes SET evict = $2 WHERE machine_id = $1")
            .bind(machine_uuid(machine)?)
            .bind(evict)
            .execute(&self.pool)
            .await
            .map_err(backend)?;
        Ok(done.rows_affected() == 1)
    }

    async fn set_rollback(
        &self,
        machine: &MachineId,
        rollback: Option<(DrbdRollback, &str)>,
    ) -> Result<bool, RepositoryError> {
        let done = sqlx::query(
            "UPDATE lake_drbd_nodes SET rollback = $2, rollback_for = $3 WHERE machine_id = $1",
        )
        .bind(machine_uuid(machine)?)
        .bind(rollback.map(|(r, _)| r.as_str()))
        .bind(rollback.map(|(_, of)| of))
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        Ok(done.rows_affected() == 1)
    }

    async fn forget(&self, machine: &MachineId) -> Result<(), RepositoryError> {
        sqlx::query("DELETE FROM lake_drbd_nodes WHERE machine_id = $1")
            .bind(machine_uuid(machine)?)
            .execute(&self.pool)
            .await
            .map_err(backend)?;
        Ok(())
    }

    async fn address(&self) -> Result<Option<String>, RepositoryError> {
        let row = sqlx::query("SELECT address FROM lake_drbd_settings WHERE id")
            .fetch_optional(&self.pool)
            .await
            .map_err(backend)?;
        match row {
            Some(row) => row.try_get("address").map_err(backend),
            None => Ok(None),
        }
    }

    async fn set_address(&self, address: Option<&str>) -> Result<(), RepositoryError> {
        sqlx::query(
            "INSERT INTO lake_drbd_settings (id, address, updated_at) VALUES (true, $1, now()) \
             ON CONFLICT (id) DO UPDATE SET address = EXCLUDED.address, updated_at = now()",
        )
        .bind(address)
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        Ok(())
    }
}
