//! The advisors' directory as the core keeps it (decision 0098, rulings 1
//! and 8): each page of the directory step's values reads (code, e-mail,
//! office, state) into `quality.advisors`, the first page replacing it;
//! then every person is linked again ([`crate::advisor_links`]) and the
//! links of deleted accounts are swept. Nothing here logs an e-mail or a
//! code.

use axum::http::StatusCode;
use serde_json::Value;
use sqlx::PgPool;

use crate::advisor_links::{Linker, DIRECTORY_READ};
use crate::run_rows_api::{internal, refused, Refusal, RunRows, ValuesRun};

/// A directory's row: code, e-mail, office, state.
type DirectoryRow = (String, Option<String>, Option<String>, Option<bool>);

fn directory_row(row: &[Value]) -> Option<DirectoryRow> {
    let text = |v: &Value| match v {
        Value::Null => Some(None),
        Value::String(s) => Some(Some(s.clone())),
        _ => None,
    };
    let [code, email, office, active] = row else {
        return None;
    };
    let active = match active {
        Value::Null => None,
        Value::Bool(b) => Some(*b),
        _ => return None,
    };
    Some((text(code)??, text(email)?, text(office)?, active))
}

/// A page of the directory from an evaluate's values read: the first page
/// replaces the directory, the others add to it; then every person is
/// linked again. A read that is not the directory's is refused.
pub(crate) async fn take(
    pool: &PgPool,
    linker: Option<&Linker>,
    run: &ValuesRun,
    rows: &RunRows,
) -> Result<(), Refusal> {
    let page = rows
        .statement
        .strip_prefix(DIRECTORY_READ)
        .and_then(|p| p.strip_prefix('_'))
        .and_then(|p| p.parse::<u64>().ok())
        .filter(|_| run.bundle.statements.iter().any(|s| s.id == rows.statement))
        .ok_or_else(|| refused(StatusCode::UNPROCESSABLE_ENTITY, "not_a_directory_read"))?;
    let parsed: Vec<DirectoryRow> = rows
        .rows
        .iter()
        .map(|r| directory_row(r))
        .collect::<Option<_>>()
        .ok_or_else(|| refused(StatusCode::UNPROCESSABLE_ENTITY, "rows_invalid"))?;
    let mut tx = pool.begin().await.map_err(internal)?;
    if page == 0 {
        sqlx::query("DELETE FROM quality.advisors")
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    for (code, email, office, active) in &parsed {
        sqlx::query(
            "INSERT INTO quality.advisors (code, email, office, active, run) \
             VALUES ($1, $2, $3, $4, $5) ON CONFLICT (code) DO UPDATE \
             SET email = EXCLUDED.email, office = EXCLUDED.office, active = EXCLUDED.active, \
             run = EXCLUDED.run, updated_at = now()",
        )
        .bind(code)
        .bind(email.as_deref().map(|e| e.trim().to_lowercase()))
        .bind(office)
        .bind(active)
        .bind(&run.run)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    if let Some(linker) = linker {
        match linker.relink_all().await {
            Ok(changed) => tracing::info!(run = run.run, page, changed, "advisor links"),
            Err(e) => tracing::error!(run = run.run, "advisor links: {e}"),
        }
        match linker.forget_gone().await {
            Ok(0) => {}
            Ok(gone) => tracing::info!(gone, "advisor links of deleted accounts removed"),
            Err(e) => tracing::error!("advisor links of deleted accounts: {e}"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_directory_row_is_text_text_text_and_a_boolean() {
        let ok = [
            json!("5001"),
            json!("a@example.com"),
            json!("101"),
            json!(true),
        ];
        assert_eq!(
            directory_row(&ok),
            Some((
                "5001".into(),
                Some("a@example.com".into()),
                Some("101".into()),
                Some(true)
            ))
        );
        let nulls = [json!("5001"), Value::Null, Value::Null, Value::Null];
        assert_eq!(
            directory_row(&nulls),
            Some(("5001".into(), None, None, None))
        );
        assert_eq!(
            directory_row(&[Value::Null, Value::Null, Value::Null, Value::Null]),
            None
        );
        assert_eq!(
            directory_row(&[json!(5001), Value::Null, Value::Null, Value::Null]),
            None
        );
        assert_eq!(directory_row(&ok[..3]), None);
    }
}
