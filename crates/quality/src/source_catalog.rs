//! A source's Trino catalog (decision 0090, point 7.5; the ruling of
//! 2026-12-01 on gap A): `src_<source>`, made by a `catalog` job that a job
//! runner runs as `job_catalog`. The core never talks to Trino: it says
//! what the catalog is to be and hands the job over.
//!
//! - **Saved or changed**: the source's listing (`tables`, queued on every
//!   save) runs as a chain whose first step is the `catalog` job, a setup
//!   keyed by the source whose fingerprint is the catalog's properties and
//!   the source's creation: the orchestrator runs it when they changed,
//!   and skips it while they are those it last made.
//! - **Deleted**: a `catalog` job of its own, which only drops it.
//!
//! The job drops the catalog if there and creates it again, so running it
//! twice changes nothing.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::firing::queue_job;
use crate::schedules_api::{Setup, Step};
use crate::source::flag;

/// The job's kind.
pub const KIND: &str = "catalog";

/// What a source's catalog is to be: its driver (which names Trino's
/// connector), its JDBC URL with no secret, and the setup's fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub driver: String,
    pub connection_url: String,
    pub fingerprint: String,
}

/// The JDBC URL Trino's connector for `driver` reads the source at, from
/// its fields (never a secret: the user and password go with each
/// statement as extra credentials); `None` for a driver Trino does not
/// read or a source without a host. MySQL's names no database: Trino's
/// connector refuses one in the URL, and lists every database as a schema.
pub fn connection_url(driver: &str, fields: &BTreeMap<String, String>) -> Option<String> {
    let field = |k: &str| fields.get(k).map(|v| v.trim()).filter(|v| !v.is_empty());
    let host = field("host")?;
    let port = |default: u16| field("port").map_or(default.to_string(), str::to_owned);
    let options = field("options").map(|o| o.trim_start_matches([';', '?', '&']));
    let query = |url: String| match options {
        Some(o) if !o.is_empty() => format!("{url}?{o}"),
        _ => url,
    };
    let url = match driver {
        "postgres" => query(format!(
            "jdbc:postgresql://{host}:{}/{}",
            port(5432),
            field("database")?
        )),
        "mysql" => query(format!("jdbc:mysql://{host}:{}", port(3306))),
        "oracle" => query(format!(
            "jdbc:oracle:thin:@//{host}:{}/{}",
            port(1521),
            field("service")?
        )),
        "sqlserver" => {
            let mut u = format!(
                "jdbc:sqlserver://{host}:{};databaseName={}",
                port(1433),
                field("database")?
            );
            if flag(fields, "trust_server_certificate") {
                u.push_str(";trustServerCertificate=true");
            }
            if let Some(o) = options.filter(|o| !o.is_empty()) {
                u.push(';');
                u.push_str(o);
            }
            u
        }
        _ => return None,
    };
    Some(url)
}

/// The setup's fingerprint: the catalog's properties and the source's
/// creation, so a source deleted and saved again is made again.
pub fn fingerprint(driver: &str, connection_url: &str, created_at: DateTime<Utc>) -> String {
    let text = format!(
        "{driver}\n{connection_url}\n{}",
        created_at.timestamp_micros()
    );
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

/// A source's driver, fields and creation.
type SourceRow = (
    String,
    sqlx::types::Json<BTreeMap<String, String>>,
    DateTime<Utc>,
);

/// What `source`'s catalog is to be, as saved now; `None` when it is not
/// saved (deleted) or Trino does not read it.
pub async fn wanted(pool: &PgPool, source: &str) -> Result<Option<Wanted>, sqlx::Error> {
    let row: Option<SourceRow> =
        sqlx::query_as("SELECT driver, fields, created_at FROM quality.sources WHERE name = $1")
            .bind(source)
            .fetch_optional(pool)
            .await?;
    Ok(row.and_then(|(driver, fields, created_at)| {
        let connection_url = connection_url(&driver, &fields.0)?;
        Some(Wanted {
            fingerprint: fingerprint(&driver, &connection_url, created_at),
            driver,
            connection_url,
        })
    }))
}

/// The `catalog` step that comes first in a chain reading `source`: a
/// setup, run only when `fingerprint` is not the one last made.
pub fn setup_step(source: &str, fingerprint: &str) -> Step {
    Step {
        kind: KIND.into(),
        parameters: json!({ "source": source }),
        setup: Some(Setup {
            key: format!("source:{source}"),
            fingerprint: fingerprint.into(),
        }),
    }
}

/// Queues a `catalog` job for `source`: one that drops its catalog once
/// the source is deleted.
pub async fn queue(tx: &mut Transaction<'_, Postgres>, source: &str) -> Result<Uuid, sqlx::Error> {
    queue_job(tx, KIND, None, &json!({ "source": source })).await
}

/// Queues the drop of a deleted source's catalog. The source is deleted
/// either way: a drop that could not be queued is logged.
pub async fn drop_after_delete(pool: &PgPool, source: &str) {
    let queued = async {
        let mut tx = pool.begin().await?;
        queue(&mut tx, source).await?;
        tx.commit().await
    };
    if let Err(e) = queued.await {
        tracing::warn!(source, "dropping the catalog after deleting: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    #[test]
    fn each_driver_names_its_url_with_no_secret() {
        let pg = fields(&[("host", "db"), ("database", "core"), ("password", "x")]);
        assert_eq!(
            connection_url("postgres", &pg).as_deref(),
            Some("jdbc:postgresql://db:5432/core")
        );
        let my = fields(&[("host", "db"), ("port", "3307"), ("database", "core")]);
        assert_eq!(
            connection_url("mysql", &my).as_deref(),
            Some("jdbc:mysql://db:3307")
        );
        let ora = fields(&[("host", "db"), ("service", "ORCL")]);
        assert_eq!(
            connection_url("oracle", &ora).as_deref(),
            Some("jdbc:oracle:thin:@//db:1521/ORCL")
        );
        let ms = fields(&[
            ("host", "sqlserver"),
            ("database", "demo"),
            ("options", "encrypt=false"),
            ("trust_server_certificate", "true"),
        ]);
        assert_eq!(
            connection_url("sqlserver", &ms).as_deref(),
            Some(
                "jdbc:sqlserver://sqlserver:1433;databaseName=demo;\
                 trustServerCertificate=true;encrypt=false"
            )
        );
        let pg_opts = fields(&[("host", "db"), ("database", "c"), ("options", "?ssl=true")]);
        assert_eq!(
            connection_url("postgres", &pg_opts).as_deref(),
            Some("jdbc:postgresql://db:5432/c?ssl=true")
        );
        assert_eq!(connection_url("openedge", &pg), None);
        assert_eq!(connection_url("postgres", &fields(&[("host", "db")])), None);
    }

    #[test]
    fn the_setup_runs_again_when_the_catalog_or_the_source_changes() {
        let at = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let later = DateTime::from_timestamp(1_700_000_001, 0).unwrap();
        let one = fingerprint("postgres", "jdbc:postgresql://db:5432/c", at);
        assert_eq!(
            one,
            fingerprint("postgres", "jdbc:postgresql://db:5432/c", at)
        );
        assert_ne!(
            one,
            fingerprint("postgres", "jdbc:postgresql://db:5433/c", at)
        );
        assert_ne!(
            one,
            fingerprint("postgres", "jdbc:postgresql://db:5432/c", later)
        );
        let step = setup_step("core", &one);
        assert_eq!(step.kind, KIND);
        assert_eq!(step.parameters, json!({ "source": "core" }));
        let setup = step.setup.unwrap();
        assert_eq!(
            (setup.key.as_str(), setup.fingerprint.len()),
            ("source:core", 64)
        );
    }
}
