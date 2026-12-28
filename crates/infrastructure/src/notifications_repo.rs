//! Postgres adapter for the [`NotificationStore`] port, over `notifications`
//! and `notification_reads` (migration 0061). Every change announces itself
//! on the `notifications` channel inside its own transaction (Postgres
//! delivers a notice only once it commits): the payload is the row's id, or
//! `account:<id>` when a person's read state changed. [`apply_in`] lets a
//! producer of the core write in the same transaction as its own change
//! (the outbox).

use std::time::SystemTime;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use domain::notifications::{
    Audience, Fact, FactKind, Notification, NotificationChange, NotificationFinish,
    NotificationState, NotificationStore, NotificationWrite, PersonalState, Progress, Texts,
    Written, FACTS_MAX, RETENTION, TITLE_MAX,
};
use domain::{AdminId, RepositoryError};
use sqlx::postgres::{PgConnection, PgPool, PgRow};
use sqlx::Row;

use crate::admin_repo::backend;

/// What never ages out while it is kept: an operation under way, and an
/// alert of Grafana's still firing (`core:alert:…` not `done`: Grafana says
/// nothing new while it fires, yet it must not vanish after
/// [`RETENTION`]).
const LASTING: &str = "(n.state = 'running' OR (n.key LIKE 'core:alert:%' AND n.state <> 'done'))";

/// The channel every change is announced on.
pub const CHANNEL: &str = "notifications";

/// A Postgres-backed [`NotificationStore`].
#[derive(Debug, Clone)]
pub struct PgNotifications {
    pool: PgPool,
}

impl PgNotifications {
    /// Build the store over an existing pool.
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

const COLUMNS: &str = "n.id::text AS id, n.seq, n.key, n.producer, n.state, \
    n.title_es, n.title_en, n.detail_es, n.detail_en, n.stage_es, n.stage_en, \
    n.step, n.steps, n.link, n.facts, n.audience_kind, n.audience_action, n.audience_resource, \
    n.audience_also, n.created_at, n.updated_at, n.state_changed_at, n.removed_at, \
    r.read_at, r.dismissed_at";

/// The permissions an "all of" audience needs beyond its first (migration
/// 0063: `[{action, resource}]`), read strictly: an entry not understood
/// is kept as a permission no one has, so the notification is shown to
/// fewer people, never to more.
fn also_of(raw: Option<serde_json::Value>) -> Vec<(String, String)> {
    let Some(serde_json::Value::Array(items)) = raw else {
        return Vec::new();
    };
    items
        .iter()
        .map(|i| {
            let field = |k: &str| {
                i.get(k)
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            };
            match (field("action"), field("resource")) {
                (Some(a), Some(r)) => (a, r),
                _ => ("core:Nobody".to_owned(), "-".to_owned()),
            }
        })
        .collect()
}

/// [`also_of`]'s inverse: none for a plain audience.
fn also_json(audience: &Audience) -> Option<serde_json::Value> {
    match audience {
        Audience::AllOf(all) if all.len() > 1 => Some(serde_json::Value::Array(
            all[1..]
                .iter()
                .map(|(a, r)| serde_json::json!({"action": a, "resource": r}))
                .collect(),
        )),
        _ => None,
    }
}

fn texts(es: Option<String>, en: Option<String>) -> Option<Texts> {
    match (es, en) {
        (Some(es), Some(en)) => Some(Texts { es, en }),
        _ => None,
    }
}

/// Facts as kept (`[{label: {es, en}, value}]`), read leniently: an entry
/// not understood is left out.
fn facts_of(raw: Option<serde_json::Value>) -> Vec<Fact> {
    let Some(serde_json::Value::Array(items)) = raw else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|f| {
            let text = |v: &serde_json::Value| v.as_str().map(str::to_string);
            let kind = match f.get("kind").and_then(serde_json::Value::as_str) {
                None => FactKind::Text,
                Some(k) => FactKind::parse(k).ok()?,
            };
            Some(Fact {
                label: Texts {
                    es: text(&f["label"]["es"])?,
                    en: text(&f["label"]["en"])?,
                },
                value: text(&f["value"])?,
                kind,
            })
        })
        .collect()
}

/// Facts to keep: `None` when there are none (the column stays NULL).
fn facts_json(facts: &[Fact]) -> Option<serde_json::Value> {
    (!facts.is_empty()).then(|| {
        serde_json::Value::Array(
            facts
                .iter()
                .map(|f| {
                    let mut out = serde_json::json!({
                        "label": {"es": f.label.es, "en": f.label.en},
                        "value": f.value,
                    });
                    // A text fact is kept as before (no `kind`).
                    if f.kind != FactKind::Text {
                        out["kind"] = f.kind.as_str().into();
                    }
                    out
                })
                .collect(),
        )
    })
}

fn time(t: DateTime<Utc>) -> SystemTime {
    t.into()
}

fn row_to(row: &PgRow) -> Result<(Notification, PersonalState), sqlx::Error> {
    let state: String = row.try_get("state")?;
    let audience = match row.try_get::<String, _>("audience_kind")?.as_str() {
        "admin" => Audience::Admin,
        _ => {
            let action: String = row.try_get("audience_action")?;
            let resource: String = row.try_get("audience_resource")?;
            let also = also_of(row.try_get("audience_also")?);
            if also.is_empty() {
                Audience::Permission { action, resource }
            } else {
                let mut all = vec![(action, resource)];
                all.extend(also);
                Audience::AllOf(all)
            }
        }
    };
    let step: Option<i32> = row.try_get("step")?;
    let steps: Option<i32> = row.try_get("steps")?;
    let stage = texts(row.try_get("stage_es")?, row.try_get("stage_en")?);
    let progress = (stage.is_some() || step.is_some()).then(|| Progress {
        stage,
        step: step.map(|v| v.unsigned_abs()),
        steps: steps.map(|v| v.unsigned_abs()),
    });
    let n = Notification {
        id: row.try_get("id")?,
        seq: row.try_get("seq")?,
        key: row.try_get("key")?,
        producer: row.try_get("producer")?,
        state: NotificationState::parse(&state).unwrap_or(NotificationState::Notice),
        title: Texts {
            es: row.try_get("title_es")?,
            en: row.try_get("title_en")?,
        },
        detail: texts(row.try_get("detail_es")?, row.try_get("detail_en")?),
        progress,
        link: row.try_get("link")?,
        facts: facts_of(row.try_get("facts")?),
        audience,
        created_at: time(row.try_get("created_at")?),
        updated_at: time(row.try_get("updated_at")?),
        state_changed_at: time(row.try_get("state_changed_at")?),
        removed: row
            .try_get::<Option<DateTime<Utc>>, _>("removed_at")?
            .is_some(),
    };
    let personal = PersonalState {
        read_at: row
            .try_get::<Option<DateTime<Utc>>, _>("read_at")?
            .map(time),
        dismissed_at: row
            .try_get::<Option<DateTime<Utc>>, _>("dismissed_at")?
            .map(time),
    };
    Ok((n, personal))
}

/// Write `change` on `conn` (inside the caller's transaction, if it has
/// one) and announce it. `None`: a removal of a key that is not there.
/// An upsert identical to the kept row changes nothing (`changed: false`):
/// no new `seq`, no announcement, its age is not renewed.
pub async fn apply_in(
    conn: &mut PgConnection,
    change: &NotificationChange,
) -> Result<Option<Written>, sqlx::Error> {
    let written = match change {
        NotificationChange::Upsert(w) => Some(upsert(conn, w).await?),
        NotificationChange::Finish(f) => finish(conn, f).await?,
        NotificationChange::Remove(key) => sqlx::query_scalar::<_, String>(
            "UPDATE notifications SET removed_at = now(), updated_at = now(), \
                 seq = nextval('notifications_seq') \
             WHERE key = $1 AND removed_at IS NULL RETURNING id::text",
        )
        .bind(key.as_str())
        .fetch_optional(&mut *conn)
        .await?
        .map(|id| Written { id, changed: true }),
    };
    if let Some(w) = written.as_ref().filter(|w| w.changed) {
        sqlx::query("SELECT pg_notify($1, $2)")
            .bind(CHANNEL)
            .bind(&w.id)
            .execute(&mut *conn)
            .await?;
    }
    Ok(written)
}

/// A row's own fields, to tell whether an upsert changes anything.
const FIELDS: &str = "state, title_es, title_en, detail_es, detail_en, stage_es, \
    stage_en, step, steps, link, facts, audience_kind, audience_action, audience_resource, audience_also";

async fn upsert(conn: &mut PgConnection, w: &NotificationWrite) -> Result<Written, sqlx::Error> {
    let (kind, action, resource) = match &w.audience {
        Audience::Admin => ("admin", None, None),
        Audience::Permission { action, resource } => {
            ("permission", Some(action.as_str()), Some(resource.as_str()))
        }
        Audience::AllOf(all) => match all.first() {
            Some((a, r)) => ("permission", Some(a.as_str()), Some(r.as_str())),
            None => ("admin", None, None),
        },
    };
    let also = also_json(&w.audience);
    let progress = w.progress.clone().unwrap_or_default();
    let stage = progress.stage.as_ref();
    let step = progress.step.map(|v| i32::try_from(v).unwrap_or(i32::MAX));
    let steps = progress.steps.map(|v| i32::try_from(v).unwrap_or(i32::MAX));
    let sql = format!(
        "INSERT INTO notifications AS n (key, producer, state, title_es, title_en, detail_es, \
             detail_en, stage_es, stage_en, step, steps, link, audience_kind, audience_action, \
             audience_resource, facts, audience_also) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17) \
         ON CONFLICT (key) DO UPDATE SET \
             state = EXCLUDED.state, title_es = EXCLUDED.title_es, \
             title_en = EXCLUDED.title_en, detail_es = EXCLUDED.detail_es, \
             detail_en = EXCLUDED.detail_en, stage_es = EXCLUDED.stage_es, \
             stage_en = EXCLUDED.stage_en, step = EXCLUDED.step, steps = EXCLUDED.steps, \
             link = EXCLUDED.link, facts = EXCLUDED.facts, audience_kind = EXCLUDED.audience_kind, \
             audience_action = EXCLUDED.audience_action, \
             audience_resource = EXCLUDED.audience_resource, \
             audience_also = EXCLUDED.audience_also, \
             seq = nextval('notifications_seq'), updated_at = now(), \
             state_changed_at = CASE \
                 WHEN n.state <> EXCLUDED.state OR n.removed_at IS NOT NULL THEN now() \
                 ELSE n.state_changed_at END, \
             removed_at = NULL \
         WHERE n.removed_at IS NOT NULL \
            OR ({kept}) IS DISTINCT FROM ({new}) \
         RETURNING id::text",
        kept = fields_list(FIELDS, "n."),
        new = fields_list(FIELDS, "EXCLUDED."),
    );
    let changed: Option<String> = sqlx::query_scalar(&sql)
        .bind(w.key.as_str())
        .bind(w.key.producer())
        .bind(w.state.as_str())
        .bind(&w.title.es)
        .bind(&w.title.en)
        .bind(w.detail.as_ref().map(|d| d.es.as_str()))
        .bind(w.detail.as_ref().map(|d| d.en.as_str()))
        .bind(stage.map(|s| s.es.as_str()))
        .bind(stage.map(|s| s.en.as_str()))
        .bind(step)
        .bind(steps)
        .bind(w.link.as_deref())
        .bind(kind)
        .bind(action)
        .bind(resource)
        .bind(facts_json(&w.facts))
        .bind(also)
        .fetch_optional(&mut *conn)
        .await?;
    if let Some(id) = changed {
        return Ok(Written { id, changed: true });
    }
    let id = sqlx::query_scalar("SELECT id::text FROM notifications WHERE key = $1")
        .bind(w.key.as_str())
        .fetch_one(&mut *conn)
        .await?;
    Ok(Written { id, changed: false })
}

/// End the kept row of `f.key` (see [`NotificationFinish`]): `None` when
/// it is not kept, removed, or in that state already.
async fn finish(
    conn: &mut PgConnection,
    f: &NotificationFinish,
) -> Result<Option<Written>, sqlx::Error> {
    let id = sqlx::query_scalar::<_, String>(
        "UPDATE notifications AS n SET state = $2, \
             title_es = left($3 || n.title_es, $5), title_en = left($4 || n.title_en, $5), \
             facts = (SELECT jsonb_agg(e ORDER BY i) \
                 FROM jsonb_array_elements(COALESCE(n.facts, '[]'::jsonb) \
                     || COALESCE($6, '[]'::jsonb)) WITH ORDINALITY AS t(e, i) \
                 WHERE i <= $7), \
             seq = nextval('notifications_seq'), updated_at = now(), state_changed_at = now() \
         WHERE n.key = $1 AND n.removed_at IS NULL AND n.state <> $2 \
         RETURNING id::text",
    )
    .bind(f.key.as_str())
    .bind(f.state.as_str())
    .bind(&f.title_prefix.es)
    .bind(&f.title_prefix.en)
    .bind(i32::try_from(TITLE_MAX).unwrap_or(i32::MAX))
    .bind(facts_json(&f.facts))
    .bind(i64::try_from(FACTS_MAX).unwrap_or(i64::MAX))
    .fetch_optional(&mut *conn)
    .await?;
    Ok(id.map(|id| Written { id, changed: true }))
}

/// `state, title_es…` with each name prefixed.
fn fields_list(fields: &str, prefix: &str) -> String {
    fields
        .split(", ")
        .map(|f| format!("{prefix}{f}"))
        .collect::<Vec<_>>()
        .join(", ")
}

async fn announce_account(pool: &PgPool, account: &AdminId) -> Result<(), RepositoryError> {
    sqlx::query("SELECT pg_notify($1, $2)")
        .bind(CHANNEL)
        .bind(format!("account:{}", account.as_str()))
        .execute(pool)
        .await
        .map_err(backend)?;
    Ok(())
}

#[async_trait]
impl NotificationStore for PgNotifications {
    async fn apply(&self, change: &NotificationChange) -> Result<Option<Written>, RepositoryError> {
        let mut tx = self.pool.begin().await.map_err(backend)?;
        let written = apply_in(&mut tx, change).await.map_err(backend)?;
        tx.commit().await.map_err(backend)?;
        Ok(written)
    }

    async fn list(
        &self,
        account: &AdminId,
        limit: u32,
    ) -> Result<Vec<(Notification, PersonalState)>, RepositoryError> {
        let sql = format!(
            "SELECT {COLUMNS} FROM notifications n \
             LEFT JOIN notification_reads r ON r.notification_id = n.id AND r.account_id = $1::uuid \
             WHERE n.removed_at IS NULL \
               AND ({LASTING} OR n.updated_at >= now() - make_interval(secs => $3)) \
             ORDER BY n.updated_at DESC, n.seq DESC LIMIT $2"
        );
        let rows = sqlx::query(&sql)
            .bind(account.as_str())
            .bind(i64::from(limit))
            .bind(RETENTION.as_secs_f64())
            .fetch_all(&self.pool)
            .await
            .map_err(backend)?;
        rows.iter()
            .map(row_to)
            .collect::<Result<_, _>>()
            .map_err(backend)
    }

    async fn since(
        &self,
        account: &AdminId,
        seq: i64,
        limit: u32,
    ) -> Result<Vec<(Notification, PersonalState)>, RepositoryError> {
        let sql = format!(
            "SELECT {COLUMNS} FROM notifications n \
             LEFT JOIN notification_reads r ON r.notification_id = n.id AND r.account_id = $1::uuid \
             WHERE n.seq > $2 ORDER BY n.seq LIMIT $3"
        );
        let rows = sqlx::query(&sql)
            .bind(account.as_str())
            .bind(seq)
            .bind(i64::from(limit))
            .fetch_all(&self.pool)
            .await
            .map_err(backend)?;
        rows.iter()
            .map(row_to)
            .collect::<Result<_, _>>()
            .map_err(backend)
    }

    async fn get(&self, id: &str) -> Result<Option<Notification>, RepositoryError> {
        let Ok(id) = uuid::Uuid::parse_str(id) else {
            return Ok(None);
        };
        let sql = format!(
            "SELECT {COLUMNS} FROM notifications n \
             LEFT JOIN notification_reads r ON false WHERE n.id = $1"
        );
        let row = sqlx::query(&sql)
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(backend)?;
        row.as_ref()
            .map(row_to)
            .transpose()
            .map(|r| r.map(|(n, _)| n))
            .map_err(backend)
    }

    async fn last_seq(&self) -> Result<i64, RepositoryError> {
        sqlx::query_scalar("SELECT coalesce(max(seq), 0) FROM notifications")
            .fetch_one(&self.pool)
            .await
            .map_err(backend)
    }

    async fn mark_read(
        &self,
        account: &AdminId,
        ids: Option<&[String]>,
    ) -> Result<(), RepositoryError> {
        let ids: Option<Vec<uuid::Uuid>> = ids.map(|ids| {
            ids.iter()
                .filter_map(|i| uuid::Uuid::parse_str(i).ok())
                .collect()
        });
        sqlx::query(
            "INSERT INTO notification_reads (notification_id, account_id, read_at) \
             SELECT id, $1::uuid, now() FROM notifications \
             WHERE removed_at IS NULL AND ($2::uuid[] IS NULL OR id = ANY($2)) \
             ON CONFLICT (notification_id, account_id) DO UPDATE SET read_at = now()",
        )
        .bind(account.as_str())
        .bind(ids)
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        announce_account(&self.pool, account).await
    }

    async fn dismiss(&self, account: &AdminId, id: &str) -> Result<(), RepositoryError> {
        let Ok(id) = uuid::Uuid::parse_str(id) else {
            return Ok(());
        };
        sqlx::query(
            "INSERT INTO notification_reads (notification_id, account_id, read_at, dismissed_at) \
             SELECT id, $1::uuid, now(), now() FROM notifications WHERE id = $2 \
             ON CONFLICT (notification_id, account_id) \
             DO UPDATE SET read_at = now(), dismissed_at = now()",
        )
        .bind(account.as_str())
        .bind(id)
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        announce_account(&self.pool, account).await
    }

    async fn running_keys(&self, prefix: &str) -> Result<Vec<String>, RepositoryError> {
        let like = format!(
            "{}%",
            prefix
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        sqlx::query_scalar(
            "SELECT key FROM notifications \
             WHERE key LIKE $1 AND state = 'running' AND removed_at IS NULL ORDER BY key",
        )
        .bind(like)
        .fetch_all(&self.pool)
        .await
        .map_err(backend)
    }

    async fn remove_producer(&self, producer: &str) -> Result<u64, RepositoryError> {
        let mut tx = self.pool.begin().await.map_err(backend)?;
        let ids: Vec<String> = sqlx::query_scalar(
            "UPDATE notifications SET removed_at = now(), updated_at = now(), \
                 seq = nextval('notifications_seq') \
             WHERE producer = $1 AND removed_at IS NULL RETURNING id::text",
        )
        .bind(producer)
        .fetch_all(&mut *tx)
        .await
        .map_err(backend)?;
        for id in &ids {
            sqlx::query("SELECT pg_notify($1, $2)")
                .bind(CHANNEL)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(backend)?;
        }
        tx.commit().await.map_err(backend)?;
        Ok(ids.len() as u64)
    }

    async fn purge(&self) -> Result<u64, RepositoryError> {
        let done = sqlx::query(&format!(
            "DELETE FROM notifications n \
             WHERE (n.removed_at IS NOT NULL OR NOT {LASTING}) \
               AND n.updated_at < now() - make_interval(secs => $1)"
        ))
        .bind(RETENTION.as_secs_f64())
        .execute(&self.pool)
        .await
        .map_err(backend)?;
        Ok(done.rows_affected())
    }
}
