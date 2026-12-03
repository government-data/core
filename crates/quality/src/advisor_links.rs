//! The link of a person to an advisor code (decision 0098, ruling 1). The
//! evaluate of the advisors' dataset reads its directory (each code with
//! its e-mail, office and state) in pages of values reads; the core keeps
//! the last one in `quality.advisors` and links each person whose e-mail
//! equals one advisor's, compared in lower case: after each page and at
//! the person's sign-in. An administrator's override (`source = 'admin'`)
//! is left alone. Each link made, changed or removed is audited. Nothing
//! here logs an e-mail or a code: accounts and counts only.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use axum::http::StatusCode;
use serde_json::Value;
use sqlx::PgPool;

use crate::run_rows_api::{internal, refused, Refusal, RunRows, ValuesRun};

/// The prefix of the directory's values reads, `advisor_directory_<page>`.
pub const DIRECTORY_READ: &str = "advisor_directory";

/// Whether `mapping` is the advisors' directory: it marks the advisors'
/// e-mail and is keyed by the advisor code alone (what the directory step
/// reads, decision 0098 ruling 8).
pub fn is_directory(mapping: &crate::mapping::Mapping) -> bool {
    mapping.key.len() == 1
        && mapping.fields.values().any(|f| {
            f.value
                .roles
                .contains(&crate::mapping::FieldRole::AdvisorEmail)
        })
}

/// The id of the directory's page `page`.
pub fn directory_page(page: u64) -> String {
    format!("{DIRECTORY_READ}_{page}")
}

/// The people's e-mail addresses, from the platform's accounts.
#[async_trait]
pub trait Emails: Send + Sync {
    /// Every account with its e-mail.
    async fn all(&self) -> Result<Vec<(String, String)>, String>;
    /// One account's e-mail, if it exists.
    async fn of(&self, account: &str) -> Result<Option<String>, String>;
}

/// Where a link the core made by itself is audited (no person made it).
#[async_trait]
pub trait LinkAudit: Send + Sync {
    /// `account`'s advisor link was made, changed or removed by the match.
    async fn relinked(&self, account: &str) -> Result<(), String>;
}

/// Who links people to advisors: the store, their e-mails, the audit.
#[derive(Clone)]
pub struct Linker {
    pool: PgPool,
    emails: Arc<dyn Emails>,
    audit: Arc<dyn LinkAudit>,
}

impl std::fmt::Debug for Linker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Linker").finish_non_exhaustive()
    }
}

/// A person's link as stored: its advisor (none: an override to none) and
/// whether an administrator set it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub advisor: Option<String>,
    pub by_admin: bool,
}

/// The advisor `email` links to: the one code whose e-mail it is; none
/// when no code or several have it.
pub fn matched(email: &str, directory: &BTreeMap<String, Vec<String>>) -> Option<String> {
    match directory
        .get(&email.trim().to_lowercase())
        .map(Vec::as_slice)
    {
        Some([code]) => Some(code.clone()),
        _ => None,
    }
}

impl Linker {
    pub fn new(pool: PgPool, emails: Arc<dyn Emails>, audit: Arc<dyn LinkAudit>) -> Self {
        Self {
            pool,
            emails,
            audit,
        }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// `account`'s e-mail; none if there is no such account.
    pub async fn email_of(&self, account: &str) -> Result<Option<String>, String> {
        self.emails.of(account).await
    }

    async fn directory(&self) -> Result<BTreeMap<String, Vec<String>>, String> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT email, code FROM quality.advisors WHERE email IS NOT NULL ORDER BY code",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| e.to_string())?;
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (email, code) in rows {
            out.entry(email).or_default().push(code);
        }
        Ok(out)
    }

    /// Every person's link by e-mail, again; how many changed.
    pub async fn relink_all(&self) -> Result<usize, String> {
        let directory = self.directory().await?;
        let current = links(&self.pool).await.map_err(|e| e.to_string())?;
        let mut changed = 0;
        for (account, email) in self.emails.all().await? {
            let want = matched(&email, &directory);
            if self.apply(&account, want, current.get(&account)).await? {
                changed += 1;
            }
        }
        Ok(changed)
    }

    /// One person's link by e-mail, again (at sign-in); whether it changed.
    pub async fn relink(&self, account: &str) -> Result<bool, String> {
        let Some(email) = self.emails.of(account).await? else {
            return Ok(false);
        };
        let directory = self.directory().await?;
        let current = link(&self.pool, account).await.map_err(|e| e.to_string())?;
        self.apply(account, matched(&email, &directory), current.as_ref())
            .await
    }

    /// Sets `account`'s link by e-mail to `want`, unless an administrator
    /// set it; audited when it changes.
    async fn apply(
        &self,
        account: &str,
        want: Option<String>,
        now: Option<&Link>,
    ) -> Result<bool, String> {
        if now.is_some_and(|l| l.by_admin) || now.and_then(|l| l.advisor.clone()) == want {
            return Ok(false);
        }
        let q = match &want {
            Some(code) => sqlx::query(
                "INSERT INTO quality.person_advisors (account, advisor, source) \
                 VALUES ($1, $2, 'email') ON CONFLICT (account) DO UPDATE \
                 SET advisor = EXCLUDED.advisor, updated_at = now() \
                 WHERE quality.person_advisors.source = 'email'",
            )
            .bind(account)
            .bind(code),
            None => sqlx::query(
                "DELETE FROM quality.person_advisors WHERE account = $1 AND source = 'email'",
            )
            .bind(account),
        };
        let done = q.execute(&self.pool).await.map_err(|e| e.to_string())?;
        if done.rows_affected() == 0 {
            return Ok(false);
        }
        self.audit.relinked(account).await?;
        Ok(true)
    }
}

/// Every person's link.
pub async fn links(pool: &PgPool) -> Result<BTreeMap<String, Link>, sqlx::Error> {
    let rows: Vec<(String, Option<String>, String)> =
        sqlx::query_as("SELECT account, advisor, source FROM quality.person_advisors")
            .fetch_all(pool)
            .await?;
    Ok(rows
        .into_iter()
        .map(|(account, advisor, source)| {
            let by_admin = source == "admin";
            (account, Link { advisor, by_admin })
        })
        .collect())
}

/// One person's link.
pub async fn link(pool: &PgPool, account: &str) -> Result<Option<Link>, sqlx::Error> {
    let row: Option<(Option<String>, String)> =
        sqlx::query_as("SELECT advisor, source FROM quality.person_advisors WHERE account = $1")
            .bind(account)
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|(advisor, source)| Link {
        advisor,
        by_admin: source == "admin",
    }))
}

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
    }
    Ok(())
}

/// The advisor codes of `offices`, from the directory.
pub async fn codes_of_offices(pool: &PgPool) -> Result<BTreeMap<String, Vec<String>>, sqlx::Error> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT office, code FROM quality.advisors WHERE office IS NOT NULL ORDER BY code",
    )
    .fetch_all(pool)
    .await?;
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (office, code) in rows {
        out.entry(office).or_default().push(code);
    }
    Ok(out)
}

/// Each office supervisor's offices.
pub async fn supervised_offices(
    pool: &PgPool,
) -> Result<BTreeMap<String, Vec<String>>, sqlx::Error> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT account, office FROM quality.supervisor_offices ORDER BY account, office",
    )
    .fetch_all(pool)
    .await?;
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (account, office) in rows {
        out.entry(account).or_default().push(office);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_email_links_to_its_one_advisor_in_any_case() {
        let mut d = BTreeMap::new();
        d.insert("a1@example.com".to_string(), vec!["5001".to_string()]);
        d.insert(
            "shared@example.com".to_string(),
            vec!["5002".to_string(), "5003".to_string()],
        );
        assert_eq!(matched(" A1@Example.COM", &d), Some("5001".into()));
        assert_eq!(matched("shared@example.com", &d), None, "several codes");
        assert_eq!(matched("other@example.com", &d), None);
    }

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
