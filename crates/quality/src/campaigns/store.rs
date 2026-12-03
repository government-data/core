//! The campaigns in PostgreSQL (`quality.campaigns`): drafts made and
//! changed, approved once, and only a draft deleted. An approved campaign
//! is never changed: what it selected is what it notified about.

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::Value;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::{AdvisorScope, Campaign, Goal, RuleScope, Schedule};

/// A campaign as stored.
#[derive(Debug, Clone, PartialEq)]
pub struct Stored {
    pub id: Uuid,
    pub campaign: Campaign,
    /// Approved, or still a draft.
    pub approved: bool,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub updated_by: String,
    pub updated_at: DateTime<Utc>,
    pub approved_by: Option<String>,
    pub approved_at: Option<DateTime<Utc>>,
}

/// Why a change was refused.
#[derive(Debug)]
pub enum StoreError {
    NotFound,
    /// It is approved: it no longer changes.
    NotDraft,
    /// Another campaign has that name (in any case).
    NameTaken,
    Database(sqlx::Error),
}

impl From<sqlx::Error> for StoreError {
    fn from(e: sqlx::Error) -> Self {
        match &e {
            sqlx::Error::Database(d) if d.constraint() == Some("campaigns_name") => Self::NameTaken,
            _ => Self::Database(e),
        }
    }
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => f.write_str("no such campaign"),
            Self::NotDraft => f.write_str("the campaign is approved"),
            Self::NameTaken => f.write_str("another campaign has that name"),
            Self::Database(e) => write!(f, "database: {e}"),
        }
    }
}

const COLUMNS: &str = "id, name, datasets, rules, advisors, starts_on, ends_on, goal, schedule, \
     state, created_by, created_at, updated_by, updated_at, approved_by, approved_at";

type Row = (
    Uuid,
    String,
    Vec<String>,
    Value,
    Value,
    NaiveDate,
    NaiveDate,
    Value,
    Value,
    String,
    String,
    DateTime<Utc>,
    String,
    DateTime<Utc>,
    Option<String>,
    Option<DateTime<Utc>>,
);

fn json<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, sqlx::Error> {
    serde_json::from_value(v).map_err(|e| sqlx::Error::Decode(e.into()))
}

fn decode(r: Row) -> Result<Stored, sqlx::Error> {
    let rules: RuleScope = json(r.3)?;
    let advisors: AdvisorScope = json(r.4)?;
    let goal: Goal = json(r.7)?;
    let schedule: Schedule = json(r.8)?;
    Ok(Stored {
        id: r.0,
        campaign: Campaign {
            name: r.1,
            datasets: r.2,
            rules,
            advisors,
            starts_on: r.5,
            ends_on: r.6,
            goal,
            schedule,
        },
        approved: r.9 == "approved",
        created_by: r.10,
        created_at: r.11,
        updated_by: r.12,
        updated_at: r.13,
        approved_by: r.14,
        approved_at: r.15,
    })
}

fn to_json<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

/// Every campaign, the newest first.
pub async fn list(pool: &PgPool) -> Result<Vec<Stored>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM quality.campaigns ORDER BY starts_on DESC, lower(name)"
    ))
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(decode).collect()
}

/// One campaign.
pub async fn get(pool: &PgPool, id: Uuid) -> Result<Option<Stored>, sqlx::Error> {
    let row: Option<Row> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM quality.campaigns WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await?;
    row.map(decode).transpose()
}

/// The approved campaigns running on `day` (from their start to their
/// end, both included).
pub async fn running(pool: &PgPool, day: NaiveDate) -> Result<Vec<Stored>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM quality.campaigns WHERE state = 'approved' \
         AND starts_on <= $1 AND ends_on >= $1 ORDER BY id"
    ))
    .bind(day)
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(decode).collect()
}

/// The approved campaigns that end on `since` or later.
pub async fn approved_since(pool: &PgPool, since: NaiveDate) -> Result<Vec<Stored>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM quality.campaigns WHERE state = 'approved' AND ends_on >= $1 \
         ORDER BY id"
    ))
    .bind(since)
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(decode).collect()
}

/// A new draft by `by` in `tx`; its id.
pub async fn create(
    tx: &mut Transaction<'_, Postgres>,
    c: &Campaign,
    by: &str,
) -> Result<Uuid, StoreError> {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO quality.campaigns (id, name, datasets, rules, advisors, starts_on, ends_on, \
         goal, schedule, created_by, updated_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $10)",
    )
    .bind(id)
    .bind(&c.name)
    .bind(&c.datasets)
    .bind(to_json(&c.rules))
    .bind(to_json(&c.advisors))
    .bind(c.starts_on)
    .bind(c.ends_on)
    .bind(to_json(&c.goal))
    .bind(to_json(&c.schedule))
    .bind(by)
    .execute(&mut **tx)
    .await?;
    Ok(id)
}

/// A draft's state, locked for the rest of `tx`: refused unless a draft.
async fn draft(tx: &mut Transaction<'_, Postgres>, id: Uuid) -> Result<(), StoreError> {
    let state: Option<String> =
        sqlx::query_scalar("SELECT state FROM quality.campaigns WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    match state.as_deref() {
        None => Err(StoreError::NotFound),
        Some("draft") => Ok(()),
        Some(_) => Err(StoreError::NotDraft),
    }
}

/// A draft replaced by `c`, by `by`.
pub async fn update(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    c: &Campaign,
    by: &str,
) -> Result<(), StoreError> {
    draft(tx, id).await?;
    sqlx::query(
        "UPDATE quality.campaigns SET name = $2, datasets = $3, rules = $4, advisors = $5, \
         starts_on = $6, ends_on = $7, goal = $8, schedule = $9, updated_by = $10, \
         updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(&c.name)
    .bind(&c.datasets)
    .bind(to_json(&c.rules))
    .bind(to_json(&c.advisors))
    .bind(c.starts_on)
    .bind(c.ends_on)
    .bind(to_json(&c.goal))
    .bind(to_json(&c.schedule))
    .bind(by)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// A draft deleted.
pub async fn delete(tx: &mut Transaction<'_, Postgres>, id: Uuid) -> Result<(), StoreError> {
    draft(tx, id).await?;
    sqlx::query("DELETE FROM quality.campaigns WHERE id = $1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// A draft approved by `by`, now.
pub async fn approve(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    by: &str,
) -> Result<(), StoreError> {
    draft(tx, id).await?;
    sqlx::query(
        "UPDATE quality.campaigns SET state = 'approved', approved_by = $2, approved_at = now() \
         WHERE id = $1",
    )
    .bind(id)
    .bind(by)
    .execute(&mut **tx)
    .await?;
    Ok(())
}
