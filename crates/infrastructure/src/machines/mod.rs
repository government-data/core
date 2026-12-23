//! The machines and their join tokens in Postgres (`machines`,
//! `join_tokens`, decisions 0029 and 0066).
//! Using a token is one `UPDATE … WHERE used_at IS NULL AND expires_at > now`
//! in the same transaction that makes the machine: of two at once, one wins.

mod alerts;
mod install_files;
mod lake_data_buckets;
mod lake_drbd;
mod lake_keys;
mod lake_layers;
mod lake_moves;
mod lake_pool_plans;
mod lake_replication;
mod mint;
mod sessions;

use std::time::SystemTime;

use async_trait::async_trait;
use auth_gateway::{
    Machine, MachineChange, MachineId, MachineRegistry, MachineRole, MachineState, NewJoinToken,
    RedeemRefusal, RenewalStand, RevokedBefore, RevokedCertificate,
};
use chrono::{DateTime, Utc};
use domain::{AdminId, RepositoryError};
use sqlx::postgres::{PgPool, PgRow};
use sqlx::Row;
use uuid::Uuid;

pub use alerts::PgMachineAlerts;
pub use install_files::{sha256_hex, EmbeddedInstallFiles, JOIN_SCRIPT, LAKE_TOOL};
pub use lake_data_buckets::PgLakeDataBuckets;
pub use lake_drbd::PgLakeDrbd;
pub use lake_keys::PgLakeRootKeys;
pub use lake_layers::PgLakeLayers;
pub use lake_moves::PgLakeMoves;
pub use lake_pool_plans::PgPoolPlans;
pub use lake_replication::PgReplicationState;
pub use mint::RingJoinTokenMint;
pub use sessions::PgMachineSessions;

const COLUMNS: &str = "id::text AS id, name, role, pool, state, version, cert_serial, \
     cert_not_after, cert_serial_next, cert_not_after_next, created_at, approved_at, approved_by::text AS approved_by, retired_at, \
     retired_by::text AS retired_by, address, drives";

/// How long a machine's certificate before its renewal is still accepted
/// once the renewed one was first presented: its other services read the
/// renewed one within a minute or two (the master's agent copies it at its
/// next round, the lake proxies look every 30 s).
pub const PREVIOUS_GRACE: std::time::Duration = std::time::Duration::from_secs(600);

/// A Postgres-backed [`MachineRegistry`].
#[derive(Debug, Clone)]
pub struct PgMachines {
    pool: PgPool,
}

impl PgMachines {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// The machine an `UPDATE … RETURNING` changed, or why it changed none.
    async fn changed(
        &self,
        id: Uuid,
        row: Option<PgRow>,
    ) -> Result<MachineChange, RepositoryError> {
        match row {
            Some(row) => Ok(MachineChange::Done(Box::new(machine(&row)?))),
            None => self.state_of(id).await,
        }
    }

    /// The state of machine `id`, if it exists.
    async fn state_of(&self, id: Uuid) -> Result<MachineChange, RepositoryError> {
        let state: Option<String> = sqlx::query_scalar("SELECT state FROM machines WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(backend)?;
        Ok(match state {
            Some(state) => MachineChange::NotAllowed(parse_state(&state)?),
            None => MachineChange::NotFound,
        })
    }
}

fn backend(e: sqlx::Error) -> RepositoryError {
    RepositoryError::Backend(e.to_string())
}

fn is_unique_violation(e: &sqlx::Error) -> bool {
    e.as_database_error()
        .and_then(|d| d.code())
        .is_some_and(|c| c == "23505")
}

fn parse_state(raw: &str) -> Result<MachineState, RepositoryError> {
    MachineState::parse(raw).ok_or_else(|| RepositoryError::Backend(format!("state {raw:?}")))
}

fn time(at: Option<DateTime<Utc>>) -> Option<SystemTime> {
    at.map(SystemTime::from)
}

fn machine(row: &PgRow) -> Result<Machine, RepositoryError> {
    let get = |c: &str| row.try_get::<Option<String>, _>(c).map_err(backend);
    let at = |c: &str| row.try_get::<Option<DateTime<Utc>>, _>(c).map_err(backend);
    let role: String = row.try_get("role").map_err(backend)?;
    let state: String = row.try_get("state").map_err(backend)?;
    let created_at: DateTime<Utc> = row.try_get("created_at").map_err(backend)?;
    Ok(Machine {
        id: MachineId::new(row.try_get::<String, _>("id").map_err(backend)?),
        name: row.try_get("name").map_err(backend)?,
        role: MachineRole::parse(&role)
            .ok_or_else(|| RepositoryError::Backend(format!("role {role:?}")))?,
        pool: get("pool")?,
        state: parse_state(&state)?,
        version: get("version")?,
        cert_serial: get("cert_serial")?,
        cert_not_after: time(at("cert_not_after")?),
        cert_serial_next: get("cert_serial_next")?,
        cert_not_after_next: time(at("cert_not_after_next")?),
        created_at: created_at.into(),
        approved_at: time(at("approved_at")?),
        approved_by: get("approved_by")?.map(AdminId::new),
        retired_at: time(at("retired_at")?),
        retired_by: get("retired_by")?.map(AdminId::new),
        // A query that does not select it (none today) gives none.
        address: row.try_get::<Option<String>, _>("address").ok().flatten(),
        drives: row
            .try_get::<Option<i32>, _>("drives")
            .ok()
            .flatten()
            .and_then(|d| u16::try_from(d).ok()),
    })
}

#[async_trait]
impl MachineRegistry for PgMachines {
    async fn issue_token(&self, token: &NewJoinToken) -> Result<String, RepositoryError> {
        sqlx::query_scalar(
            "INSERT INTO join_tokens (token_hash, role, pool, node, created_by, expires_at) \
             VALUES ($1, $2, $3, $6, $4::uuid, $5) RETURNING id::text",
        )
        .bind(&token.token_hash)
        .bind(token.role.as_str())
        .bind(&token.pool)
        .bind(token.created_by.as_str())
        .bind(DateTime::<Utc>::from(token.expires_at))
        .bind(&token.node)
        .fetch_one(&self.pool)
        .await
        .map_err(backend)
    }

    async fn redeem(
        &self,
        token_hash: &str,
        name: &str,
        now: SystemTime,
    ) -> Result<Result<Machine, RedeemRefusal>, RepositoryError> {
        let mut tx = self.pool.begin().await.map_err(backend)?;
        let used = sqlx::query(
            "UPDATE join_tokens SET used_at = $2 \
             WHERE token_hash = $1 AND used_at IS NULL AND expires_at > $2 \
             RETURNING id, role, pool, node",
        )
        .bind(token_hash)
        .bind(DateTime::<Utc>::from(now))
        .fetch_optional(&mut *tx)
        .await
        .map_err(backend)?;
        let Some(used) = used else {
            return Ok(Err(RedeemRefusal::Token));
        };
        let token: Uuid = used.try_get("id").map_err(backend)?;
        let role: String = used.try_get("role").map_err(backend)?;
        let pool: Option<String> = used.try_get("pool").map_err(backend)?;
        let node: Option<String> = used.try_get("node").map_err(backend)?;
        if node.is_some_and(|node| node != name) {
            // Dropping the transaction rolls it back: the token stays unused.
            return Ok(Err(RedeemRefusal::NodeName));
        }
        let made = sqlx::query(&format!(
            "INSERT INTO machines (name, role, pool) VALUES ($1, $2, $3) RETURNING {COLUMNS}"
        ))
        .bind(name)
        .bind(&role)
        .bind(&pool)
        .fetch_one(&mut *tx)
        .await;
        let made = match made {
            Ok(row) => machine(&row)?,
            // Dropping the transaction rolls it back: the token stays unused.
            Err(e) if is_unique_violation(&e) => return Ok(Err(RedeemRefusal::NameTaken)),
            Err(e) => return Err(backend(e)),
        };
        sqlx::query("UPDATE join_tokens SET machine_id = $1::uuid WHERE id = $2")
            .bind(made.id.as_str())
            .bind(token)
            .execute(&mut *tx)
            .await
            .map_err(backend)?;
        tx.commit().await.map_err(backend)?;
        Ok(Ok(made))
    }

    async fn create_approved(
        &self,
        name: &str,
        role: MachineRole,
        now: SystemTime,
    ) -> Result<Option<Machine>, RepositoryError> {
        let made = sqlx::query(&format!(
            "INSERT INTO machines (name, role, state, approved_at) \
             VALUES ($1, $2, 'approved', $3) RETURNING {COLUMNS}"
        ))
        .bind(name)
        .bind(role.as_str())
        .bind(DateTime::<Utc>::from(now))
        .fetch_one(&self.pool)
        .await;
        match made {
            Ok(row) => machine(&row).map(Some),
            Err(e) if is_unique_violation(&e) => Ok(None),
            Err(e) => Err(backend(e)),
        }
    }

    async fn transition(
        &self,
        id: &MachineId,
        to: MachineState,
        by: &AdminId,
        now: SystemTime,
    ) -> Result<MachineChange, RepositoryError> {
        let Ok(id) = Uuid::parse_str(id.as_str()) else {
            return Ok(MachineChange::NotFound);
        };
        let from: Vec<&str> = to.reached_from().iter().map(|s| s.as_str()).collect();
        let row = sqlx::query(&format!(
            "UPDATE machines SET state = $2, \
               approved_at = CASE WHEN $2 = 'approved' THEN $4 ELSE approved_at END, \
               approved_by = CASE WHEN $2 = 'approved' THEN $3::uuid ELSE approved_by END, \
               retired_at = CASE WHEN $2 = 'retired' THEN $4 ELSE retired_at END, \
               retired_by = CASE WHEN $2 = 'retired' THEN $3::uuid ELSE retired_by END \
             WHERE id = $1 AND state = ANY($5) RETURNING {COLUMNS}"
        ))
        .bind(id)
        .bind(to.as_str())
        .bind(by.as_str())
        .bind(DateTime::<Utc>::from(now))
        .bind(&from)
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?;
        match row {
            Some(row) => Ok(MachineChange::Done(Box::new(machine(&row)?))),
            None => self.state_of(id).await,
        }
    }

    async fn record_certificate(
        &self,
        id: &MachineId,
        serial: &str,
        not_after: SystemTime,
    ) -> Result<MachineChange, RepositoryError> {
        let Ok(id) = Uuid::parse_str(id.as_str()) else {
            return Ok(MachineChange::NotFound);
        };
        // Signed again on the spot: no earlier certificate passes.
        let row = sqlx::query(&format!(
            "WITH gone AS (DELETE FROM machine_previous_certificates WHERE machine_id = $1) \
             UPDATE machines SET cert_serial = $2, cert_not_after = $3, \
               cert_serial_next = NULL, cert_not_after_next = NULL, renew_requested_at = NULL \
             WHERE id = $1 AND state <> 'retired' RETURNING {COLUMNS}"
        ))
        .bind(id)
        .bind(serial)
        .bind(DateTime::<Utc>::from(not_after))
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?;
        self.changed(id, row).await
    }

    async fn record_next_certificate(
        &self,
        id: &MachineId,
        serial: &str,
        not_after: SystemTime,
    ) -> Result<MachineChange, RepositoryError> {
        let Ok(id) = Uuid::parse_str(id.as_str()) else {
            return Ok(MachineChange::NotFound);
        };
        let row = sqlx::query(&format!(
            "UPDATE machines SET cert_serial_next = $2, cert_not_after_next = $3, \
               renew_requested_at = NULL \
             WHERE id = $1 AND state <> 'retired' RETURNING {COLUMNS}"
        ))
        .bind(id)
        .bind(serial)
        .bind(DateTime::<Utc>::from(not_after))
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?;
        self.changed(id, row).await
    }

    async fn promote_next_certificate(
        &self,
        id: &MachineId,
        serial: &str,
    ) -> Result<MachineChange, RepositoryError> {
        let Ok(id) = Uuid::parse_str(id.as_str()) else {
            return Ok(MachineChange::NotFound);
        };
        // The one in use until now stays accepted for PREVIOUS_GRACE.
        let row = sqlx::query(&format!(
            "WITH old AS (SELECT id, cert_serial FROM machines \
               WHERE id = $1 AND cert_serial_next = $2 AND state <> 'retired' FOR UPDATE), \
             up AS (UPDATE machines m SET cert_serial = m.cert_serial_next, \
               cert_not_after = m.cert_not_after_next, \
               cert_serial_next = NULL, cert_not_after_next = NULL \
               FROM old WHERE m.id = old.id RETURNING m.*), \
             prev AS (INSERT INTO machine_previous_certificates (machine_id, serial, until) \
               SELECT id, cert_serial, now() + make_interval(secs => $3) FROM old \
               WHERE cert_serial IS NOT NULL \
               ON CONFLICT (machine_id) DO UPDATE SET serial = EXCLUDED.serial, until = EXCLUDED.until) \
             SELECT {COLUMNS} FROM up"
        ))
        .bind(id)
        .bind(serial)
        .bind(PREVIOUS_GRACE.as_secs_f64())
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?;
        self.changed(id, row).await
    }

    async fn adopt_certificate(
        &self,
        id: &MachineId,
        recorded: &str,
        serial: &str,
        not_after: SystemTime,
    ) -> Result<Option<Machine>, RepositoryError> {
        let Ok(id) = Uuid::parse_str(id.as_str()) else {
            return Ok(None);
        };
        // Compare and set on the serial read: of two at once, the second
        // waits on the row's lock, sees the serial changed and changes
        // nothing. The recorded one gets no grace: it is older than what
        // the machine's services present.
        let row = sqlx::query(&format!(
            "UPDATE machines SET cert_serial = $3, cert_not_after = $4, \
               cert_serial_next = NULL, cert_not_after_next = NULL \
             WHERE id = $1 AND state <> 'retired' AND cert_serial = $2 RETURNING {COLUMNS}"
        ))
        .bind(id)
        .bind(recorded)
        .bind(serial)
        .bind(DateTime::<Utc>::from(not_after))
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?;
        row.as_ref().map(machine).transpose()
    }

    async fn previous_certificate_in_grace(
        &self,
        id: &MachineId,
        serial: &str,
    ) -> Result<bool, RepositoryError> {
        let Ok(id) = Uuid::parse_str(id.as_str()) else {
            return Ok(false);
        };
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM machine_previous_certificates \
             WHERE machine_id = $1 AND lower(serial) = lower($2) AND until > now())",
        )
        .bind(id)
        .bind(serial)
        .fetch_one(&self.pool)
        .await
        .map_err(backend)
    }

    async fn request_renewals(
        &self,
        ids: &[MachineId],
        now: SystemTime,
    ) -> Result<(), RepositoryError> {
        let ids: Vec<Uuid> = ids
            .iter()
            .filter_map(|id| Uuid::parse_str(id.as_str()).ok())
            .collect();
        sqlx::query(
            "UPDATE machines SET renew_requested_at = $2 \
             WHERE id = ANY($1) AND state = 'approved'",
        )
        .bind(&ids)
        .bind(DateTime::<Utc>::from(now))
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        Ok(())
    }

    async fn renewal_stands(&self, now: SystemTime) -> Result<Vec<RenewalStand>, RepositoryError> {
        let rows = sqlx::query(
            "SELECT m.id::text AS id, m.renew_requested_at, p.until \
             FROM machines m LEFT JOIN machine_previous_certificates p \
               ON p.machine_id = m.id AND p.until > $1 \
             WHERE m.state <> 'retired' \
               AND (m.renew_requested_at IS NOT NULL OR p.until IS NOT NULL) \
             ORDER BY m.name",
        )
        .bind(DateTime::<Utc>::from(now))
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;
        rows.iter()
            .map(|row| {
                let requested: Option<DateTime<Utc>> =
                    row.try_get("renew_requested_at").map_err(backend)?;
                let until: Option<DateTime<Utc>> = row.try_get("until").map_err(backend)?;
                Ok(RenewalStand {
                    machine: MachineId::new(row.try_get::<String, _>("id").map_err(backend)?),
                    requested_at: requested.map(Into::into),
                    grace_until: until.map(Into::into),
                })
            })
            .collect()
    }

    async fn find(&self, id: &MachineId) -> Result<Option<Machine>, RepositoryError> {
        let Ok(id) = Uuid::parse_str(id.as_str()) else {
            return Ok(None);
        };
        let sql = format!("SELECT {COLUMNS} FROM machines WHERE id = $1");
        let row = sqlx::query(&sql).bind(id).fetch_optional(&self.pool).await;
        row.map_err(backend)?.as_ref().map(machine).transpose()
    }

    async fn find_live(&self, name: &str) -> Result<Option<Machine>, RepositoryError> {
        let sql = format!("SELECT {COLUMNS} FROM machines WHERE name = $1 AND state <> 'retired'");
        let row = sqlx::query(&sql)
            .bind(name)
            .fetch_optional(&self.pool)
            .await;
        row.map_err(backend)?.as_ref().map(machine).transpose()
    }

    async fn list(&self) -> Result<Vec<Machine>, RepositoryError> {
        let sql = format!("SELECT {COLUMNS} FROM machines ORDER BY name, created_at");
        let rows = sqlx::query(&sql).fetch_all(&self.pool).await;
        rows.map_err(backend)?.iter().map(machine).collect()
    }

    async fn record_address(&self, id: &MachineId, address: &str) -> Result<(), RepositoryError> {
        let Ok(id) = Uuid::parse_str(id.as_str()) else {
            return Ok(());
        };
        sqlx::query(
            "UPDATE machines SET address = $2 \
             WHERE id = $1 AND address IS DISTINCT FROM $2",
        )
        .bind(id)
        .bind(address)
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        Ok(())
    }

    async fn record_drives(&self, id: &MachineId, drives: u16) -> Result<(), RepositoryError> {
        let Ok(id) = Uuid::parse_str(id.as_str()) else {
            return Ok(());
        };
        sqlx::query("UPDATE machines SET drives = $2 WHERE id = $1")
            .bind(id)
            .bind(i32::from(drives))
            .execute(&self.pool)
            .await
            .map_err(backend)?;
        Ok(())
    }

    async fn revoke_certificates(
        &self,
        revoked: &[RevokedCertificate],
        now: SystemTime,
    ) -> Result<Vec<bool>, RepositoryError> {
        let mut new = Vec::with_capacity(revoked.len());
        for r in revoked {
            let done = sqlx::query(
                "INSERT INTO revoked_certificates \
                   (serial, machine_name, role, not_after, reason, revoked_at) \
                 VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (serial) DO NOTHING",
            )
            .bind(
                logging::serial::from_hex(&r.serial)
                    .unwrap_or_else(|| r.serial.to_ascii_lowercase()),
            )
            .bind(&r.machine_name)
            .bind(r.role.as_str())
            .bind(r.not_after.map(DateTime::<Utc>::from))
            .bind(&r.reason)
            .bind(DateTime::<Utc>::from(now))
            .execute(&self.pool)
            .await
            .map_err(backend)?;
            new.push(done.rows_affected() == 1);
        }
        Ok(new)
    }

    async fn revoked_certificates(
        &self,
        now: SystemTime,
    ) -> Result<Vec<RevokedCertificate>, RepositoryError> {
        let rows = sqlx::query(
            "SELECT serial, machine_name, role, not_after, reason FROM revoked_certificates \
             WHERE not_after IS NULL OR not_after > $1 ORDER BY serial",
        )
        .bind(DateTime::<Utc>::from(now))
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;
        rows.iter()
            .map(|row| {
                let role: String = row.try_get("role").map_err(backend)?;
                let not_after: Option<DateTime<Utc>> = row.try_get("not_after").map_err(backend)?;
                Ok(RevokedCertificate {
                    serial: row.try_get("serial").map_err(backend)?,
                    machine_name: row.try_get("machine_name").map_err(backend)?,
                    role: MachineRole::parse(&role)
                        .ok_or_else(|| RepositoryError::Backend(format!("role {role:?}")))?,
                    not_after: not_after.map(Into::into),
                    reason: row.try_get("reason").map_err(backend)?,
                })
            })
            .collect()
    }
    async fn revoke_before(
        &self,
        revoked: &RevokedBefore,
        now: SystemTime,
    ) -> Result<bool, RepositoryError> {
        let done = sqlx::query(
            "INSERT INTO revoked_before (role, machine_name, before, reason, recorded_at) \
             VALUES ($1, $2, $3, $4, $5) \
             ON CONFLICT (role, machine_name) DO UPDATE \
               SET before = EXCLUDED.before, reason = EXCLUDED.reason, \
                   recorded_at = EXCLUDED.recorded_at \
             WHERE revoked_before.before < EXCLUDED.before",
        )
        .bind(revoked.role.as_str())
        .bind(&revoked.machine_name)
        .bind(DateTime::<Utc>::from(revoked.before))
        .bind(&revoked.reason)
        .bind(DateTime::<Utc>::from(now))
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        Ok(done.rows_affected() == 1)
    }

    async fn revoked_before(&self, now: SystemTime) -> Result<Vec<RevokedBefore>, RepositoryError> {
        let rows = sqlx::query(
            "SELECT role, machine_name, before, reason FROM revoked_before \
             WHERE before > $1 - interval '366 days' ORDER BY role, machine_name",
        )
        .bind(DateTime::<Utc>::from(now))
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;
        rows.iter()
            .map(|row| {
                let role: String = row.try_get("role").map_err(backend)?;
                let before: DateTime<Utc> = row.try_get("before").map_err(backend)?;
                Ok(RevokedBefore {
                    machine_name: row.try_get("machine_name").map_err(backend)?,
                    role: MachineRole::parse(&role)
                        .ok_or_else(|| RepositoryError::Backend(format!("role {role:?}")))?,
                    before: before.into(),
                    reason: row.try_get("reason").map_err(backend)?,
                })
            })
            .collect()
    }
}
