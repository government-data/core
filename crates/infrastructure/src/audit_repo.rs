//! Postgres adapter for the [`AuditRepository`] port, over the
//! `admin_audit_events` table.
//!
//! Timestamps cross the boundary as Unix epoch seconds, the same convention
//! [`crate::admin_repo`] uses.
//!
//! The table's trigger chains each row under the chain's head, locked until
//! the row's transaction ends (decision 0070, point 6): each insert is its own
//! short transaction, never part of a longer one, and waits at most
//! [`LOCK_TIMEOUT`] for the head, failing as any other failed write.

use domain::{
    AdminId, AuditEvent, AuditEventType, AuditFilter, AuditId, AuditRepository, EngineRead,
    NewActionAudit, NewAuditEvent, NewSilverRead, NewViewAudit, RepositoryError, ViewShown,
    SILVER_READ_ACTION,
};
use sqlx::postgres::{PgPool, Postgres};
use sqlx::{QueryBuilder, Row, Transaction};

use crate::admin_repo::{from_epoch, to_epoch};

/// Map an arbitrary sqlx error to a backend [`RepositoryError`].
fn backend(err: sqlx::Error) -> RepositoryError {
    RepositoryError::Backend(err.to_string())
}

/// How long an audit insert waits for the chain's head.
pub const LOCK_TIMEOUT: &str = "5s";

/// An insert's own transaction, with [`LOCK_TIMEOUT`].
async fn begin(pool: &PgPool) -> Result<Transaction<'static, Postgres>, RepositoryError> {
    let mut tx = pool.begin().await.map_err(backend)?;
    sqlx::query("SELECT set_config('lock_timeout', $1, true)")
        .bind(LOCK_TIMEOUT)
        .execute(&mut *tx)
        .await
        .map_err(backend)?;
    Ok(tx)
}

/// The id of the request the event is written in (`x-request-id`: the
/// core's own, or the one a module's call forwards from the request it
/// served), none outside a request.
fn request_id() -> Option<String> {
    http_kit::telemetry::current_request_id()
}

/// A Postgres-backed [`AuditRepository`].
#[derive(Debug, Clone)]
pub struct PgAuditRepository {
    pool: PgPool,
}

impl PgAuditRepository {
    /// Build the repository over an existing pool.
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait::async_trait]
impl AuditRepository for PgAuditRepository {
    async fn record(&self, event: &NewAuditEvent) -> Result<AuditId, RepositoryError> {
        let mut tx = begin(&self.pool).await?;
        let id: String = sqlx::query_scalar(
            "INSERT INTO admin_audit_events \
             (event_type, admin_id, email_attempted, ip, user_agent, occurred_at, request_id) \
             VALUES ($1, $2::uuid, $3, $4, $5, to_timestamp($6), $7) \
             RETURNING id::text",
        )
        .bind(event.event_type.as_str())
        .bind(event.admin_id.as_ref().map(AdminId::as_str))
        .bind(&event.email_attempted)
        .bind(&event.ip)
        .bind(&event.user_agent)
        .bind(to_epoch(event.occurred_at))
        .bind(request_id())
        .fetch_one(&mut *tx)
        .await
        .map_err(backend)?;
        tx.commit().await.map_err(backend)?;
        Ok(AuditId::new(id))
    }

    async fn record_action(&self, event: &NewActionAudit) -> Result<AuditId, RepositoryError> {
        let mut tx = begin(&self.pool).await?;
        let id: String = sqlx::query_scalar(
            "INSERT INTO admin_audit_events \
             (event_type, admin_id, service_account, action, resource, ip, user_agent, \
              occurred_at, job_id, request_id) \
             VALUES ($1, $2::uuid, $3, $4, $5, $6, $7, to_timestamp($8), $9::uuid, $10) \
             RETURNING id::text",
        )
        .bind(event.event_type.as_str())
        .bind(event.admin_id.as_ref().map(AdminId::as_str))
        .bind(&event.service_account)
        .bind(&event.action)
        .bind(&event.resource)
        .bind(&event.ip)
        .bind(&event.user_agent)
        .bind(to_epoch(event.occurred_at))
        .bind(&event.job_id)
        .bind(request_id())
        .fetch_one(&mut *tx)
        .await
        .map_err(backend)?;
        tx.commit().await.map_err(backend)?;
        Ok(AuditId::new(id))
    }

    async fn record_view(&self, event: &NewViewAudit) -> Result<AuditId, RepositoryError> {
        let (action, shown) = (&event.action, &event.shown);
        let mut tx = begin(&self.pool).await?;
        let id: String = sqlx::query_scalar(
            "INSERT INTO admin_audit_events \
             (event_type, admin_id, service_account, action, resource, ip, user_agent, \
              occurred_at, job_id, purpose, reference, rows_shown, fields_shown, request_id) \
             VALUES ($1, $2::uuid, $3, $4, $5, $6, $7, to_timestamp($8), $9::uuid, \
              $10, $11, $12, $13, $14) \
             RETURNING id::text",
        )
        .bind(action.event_type.as_str())
        .bind(action.admin_id.as_ref().map(AdminId::as_str))
        .bind(&action.service_account)
        .bind(&action.action)
        .bind(&action.resource)
        .bind(&action.ip)
        .bind(&action.user_agent)
        .bind(to_epoch(action.occurred_at))
        .bind(&action.job_id)
        .bind(&shown.purpose)
        .bind(&shown.reference)
        .bind(i32::try_from(shown.rows_shown).unwrap_or(i32::MAX))
        .bind(&shown.fields_shown)
        .bind(request_id())
        .fetch_one(&mut *tx)
        .await
        .map_err(backend)?;
        tx.commit().await.map_err(backend)?;
        Ok(AuditId::new(id))
    }

    async fn record_silver_read(
        &self,
        read: &NewSilverRead,
    ) -> Result<Option<AuditId>, RepositoryError> {
        let mut tx = begin(&self.pool).await?;
        let inserted = sqlx::query_scalar::<_, String>(
            "INSERT INTO admin_audit_events \
             (event_type, admin_id, service_account, action, resource, ip, user_agent, \
              occurred_at, reference, rows_shown, fields_shown, statement_digest, request_id) \
             VALUES ($1, $2::uuid, $3, $4, $5, $6, $7, to_timestamp($8), $9, $10, $11, $12, $13) \
             RETURNING id::text",
        )
        .bind(AuditEventType::SilverRead.as_str())
        .bind(read.admin_id.as_str())
        .bind(&read.reporter)
        .bind(SILVER_READ_ACTION)
        .bind(format!("pipeline/{}", read.dataset))
        .bind(&read.ip)
        .bind(&read.user_agent)
        .bind(to_epoch(read.occurred_at))
        .bind(&read.query_id)
        .bind(i32::try_from(read.rows_shown).unwrap_or(i32::MAX))
        .bind(&read.fields_shown)
        .bind(&read.statement_digest)
        .bind(request_id())
        .fetch_one(&mut *tx)
        .await;
        match inserted {
            Ok(id) => {
                tx.commit().await.map_err(backend)?;
                Ok(Some(AuditId::new(id)))
            }
            // The query's read of this dataset is already recorded: the
            // insert failed whole, its seal of the chain's head with it.
            Err(sqlx::Error::Database(e)) if e.is_unique_violation() => Ok(None),
            Err(e) => Err(backend(e)),
        }
    }

    async fn list_recent(&self, limit: u32) -> Result<Vec<AuditEvent>, RepositoryError> {
        self.list(&AuditFilter::default(), limit).await
    }

    async fn list(
        &self,
        filter: &AuditFilter,
        limit: u32,
    ) -> Result<Vec<AuditEvent>, RepositoryError> {
        let mut query = filtered(filter);
        query
            .push(" ORDER BY a.occurred_at DESC, a.id DESC LIMIT ")
            .push_bind(i64::from(limit));
        let rows = query.build().fetch_all(&self.pool).await.map_err(backend)?;
        rows.iter().map(event_of).collect()
    }
}

/// The events' columns, with who did it named from their account, and
/// `filter`'s conditions (decision 0092); the order and limit are the
/// caller's.
fn filtered(filter: &AuditFilter) -> QueryBuilder<'static, Postgres> {
    let mut q = QueryBuilder::new(
        "SELECT a.id::text AS id, a.event_type, a.admin_id::text AS admin_id, \
         a.email_attempted, a.ip, a.user_agent, \
         EXTRACT(EPOCH FROM a.occurred_at)::bigint AS occurred_at_epoch, \
         a.action, a.resource, a.job_id::text AS job_id, a.service_account, \
         coalesce(u.display_name, u.email, a.service_account) AS actor, \
         a.purpose, a.reference, a.rows_shown, a.fields_shown, a.statement_digest, a.request_id \
         FROM admin_audit_events a LEFT JOIN admin_users u ON u.id = a.admin_id \
         WHERE true",
    );
    if let Some(from) = filter.from {
        q.push(" AND a.occurred_at >= to_timestamp(")
            .push_bind(to_epoch(from))
            .push(")");
    }
    if let Some(to) = filter.to {
        q.push(" AND a.occurred_at < to_timestamp(")
            .push_bind(to_epoch(to))
            .push(")");
    }
    if !filter.event_types.is_empty() {
        let types: Vec<String> = filter
            .event_types
            .iter()
            .map(|t| t.as_str().to_string())
            .collect();
        q.push(" AND a.event_type = ANY(")
            .push_bind(types)
            .push(")");
    }
    if let Some(actor) = &filter.actor {
        q.push(
            " AND strpos(lower(concat_ws(' ', u.display_name, u.email, a.service_account)), lower(",
        )
        .push_bind(actor.clone())
        .push(")) > 0");
    }
    if let Some(resource) = &filter.resource {
        q.push(" AND strpos(a.resource, ")
            .push_bind(resource.clone())
            .push(") > 0");
    }
    if let Some(before) = &filter.before {
        // After the given event in the order of the list; none when it is
        // not an event's id.
        q.push(
            " AND (a.occurred_at, a.id) < \
             (SELECT b.occurred_at, b.id FROM admin_audit_events b WHERE b.id::text = ",
        )
        .push_bind(before.as_str().to_string())
        .push(")");
    }
    q
}

/// One row of [`filtered`] as an event.
fn event_of(row: &sqlx::postgres::PgRow) -> Result<AuditEvent, RepositoryError> {
    let event_type: String = row.try_get("event_type").map_err(backend)?;
    let event_type = AuditEventType::parse(&event_type)
        .map_err(|e| RepositoryError::Backend(format!("stored event_type: {e}")))?;
    let admin_id: Option<String> = row.try_get("admin_id").map_err(backend)?;
    let occurred_at: i64 = row.try_get("occurred_at_epoch").map_err(backend)?;
    Ok(AuditEvent {
        id: AuditId::new(row.try_get::<String, _>("id").map_err(backend)?),
        event_type,
        admin_id: admin_id.map(AdminId::new),
        email_attempted: row.try_get("email_attempted").map_err(backend)?,
        ip: row.try_get("ip").map_err(backend)?,
        user_agent: row.try_get("user_agent").map_err(backend)?,
        occurred_at: from_epoch(occurred_at),
        action: row.try_get("action").map_err(backend)?,
        resource: row.try_get("resource").map_err(backend)?,
        job_id: row.try_get("job_id").map_err(backend)?,
        service_account: row.try_get("service_account").map_err(backend)?,
        actor: row.try_get("actor").map_err(backend)?,
        view: view_shown(row)?,
        read: engine_read(row)?,
        request_id: row.try_get("request_id").map_err(backend)?,
    })
}

/// A view's reason and shape, on a row that has one (decision 0069): a row
/// without a purpose is not a view, or one recorded before it.
fn view_shown(row: &sqlx::postgres::PgRow) -> Result<Option<ViewShown>, RepositoryError> {
    let Some(purpose) = row
        .try_get::<Option<String>, _>("purpose")
        .map_err(backend)?
    else {
        return Ok(None);
    };
    let rows_shown: Option<i32> = row.try_get("rows_shown").map_err(backend)?;
    let fields_shown: Option<Vec<String>> = row.try_get("fields_shown").map_err(backend)?;
    Ok(Some(ViewShown {
        purpose,
        reference: row.try_get("reference").map_err(backend)?,
        rows_shown: rows_shown.and_then(|n| u32::try_from(n).ok()).unwrap_or(0),
        fields_shown: fields_shown.unwrap_or_default(),
    }))
}

/// A read through the query engine, on a row that has a statement's digest.
fn engine_read(row: &sqlx::postgres::PgRow) -> Result<Option<EngineRead>, RepositoryError> {
    let Some(statement_digest) = row
        .try_get::<Option<String>, _>("statement_digest")
        .map_err(backend)?
    else {
        return Ok(None);
    };
    let rows_shown: Option<i32> = row.try_get("rows_shown").map_err(backend)?;
    let fields_shown: Option<Vec<String>> = row.try_get("fields_shown").map_err(backend)?;
    Ok(Some(EngineRead {
        query_id: row.try_get("reference").map_err(backend)?,
        statement_digest,
        rows_shown: rows_shown.and_then(|n| u32::try_from(n).ok()).unwrap_or(0),
        fields_shown: fields_shown.unwrap_or_default(),
    }))
}
