//! A service account set from the server's command line (`server
//! service-account`): created, or its token rotated, with exactly the
//! policies asked, in one transaction. The new token is handed to the
//! caller to keep before the transaction commits, and is never logged.

use auth_gateway::ServiceTokens;
use platform::TokenMint;
use sqlx::PgPool;

use crate::service_tokens::PgServiceTokens;

/// What is asked.
#[derive(Debug, Clone, Copy)]
pub struct Asked<'a> {
    pub name: &'a str,
    pub policies: &'a [String],
    /// Its owner's address; `None`: the first administrator.
    pub owner: Option<&'a str>,
    /// A new token even if `held` still works.
    pub rotate: bool,
    /// The token kept from an earlier run, if any.
    pub held: Option<&'a str>,
}

/// What was done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Created,
    Rotated,
    /// The held token still works: kept, policies set.
    Kept,
}

type Failure = Box<dyn std::error::Error + Send + Sync>;

/// The account as asked; `keep` takes a new token before the database
/// does (its failure changes nothing).
pub async fn set_service_account(
    pool: &PgPool,
    asked: Asked<'_>,
    mint: &dyn TokenMint,
    keep: impl FnOnce(&str) -> std::io::Result<()>,
) -> Result<Outcome, Failure> {
    for p in asked.policies {
        known_policy(pool, p).await?;
    }
    let owner = owner(pool, asked.owner).await?;
    // Checked before the row is locked: checking a token marks when it was
    // last used, on that same row.
    let held_by = match asked.held {
        Some(held) if !asked.rotate => holder(pool, held).await,
        _ => None,
    };
    let mut tx = pool.begin().await?;
    let id: Option<String> = sqlx::query_scalar(
        "SELECT id::text FROM service_accounts WHERE owner_id = $1::uuid AND name = $2 FOR UPDATE",
    )
    .bind(&owner)
    .bind(asked.name)
    .fetch_optional(&mut *tx)
    .await?;
    let kept = id.is_some() && id == held_by;
    if kept {
        let id = id.unwrap_or_default();
        attach(&mut tx, &id, asked.policies).await?;
        tx.commit().await?;
        return Ok(Outcome::Kept);
    }
    let minted = mint.mint();
    let (id, outcome) = match id {
        Some(id) => {
            sqlx::query(
                "UPDATE service_accounts SET access_key = $2, secret_hash = $3, rotated_at = now() \
                 WHERE id = $1::uuid",
            )
            .bind(&id)
            .bind(&minted.access_key)
            .bind(&minted.secret_hash)
            .execute(&mut *tx)
            .await?;
            (id, Outcome::Rotated)
        }
        None => {
            let id: String = sqlx::query_scalar(
                "INSERT INTO service_accounts (owner_id, name, access_key, secret_hash) \
                 VALUES ($1::uuid, $2, $3, $4) RETURNING id::text",
            )
            .bind(&owner)
            .bind(asked.name)
            .bind(&minted.access_key)
            .bind(&minted.secret_hash)
            .fetch_one(&mut *tx)
            .await?;
            (id, Outcome::Created)
        }
    };
    attach(&mut tx, &id, asked.policies).await?;
    keep(&minted.token)?;
    tx.commit().await?;
    Ok(outcome)
}

/// A managed policy or one an administrator wrote.
async fn known_policy(pool: &PgPool, name: &str) -> Result<(), Failure> {
    if iam::managed::find(name).is_some() {
        return Ok(());
    }
    let custom: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM iam_policies WHERE name = $1)")
            .bind(name)
            .fetch_one(pool)
            .await?;
    if custom {
        Ok(())
    } else {
        Err(format!("--policy {name}: there is no such policy").into())
    }
}

/// The owner by address, or the first administrator.
async fn owner(pool: &PgPool, email: Option<&str>) -> Result<String, Failure> {
    let found: Option<String> = match email {
        Some(e) => {
            sqlx::query_scalar("SELECT id::text FROM admin_users WHERE lower(email) = lower($1)")
                .bind(e.trim())
                .fetch_optional(pool)
                .await?
        }
        None => {
            sqlx::query_scalar(
                "SELECT id::text FROM admin_users WHERE role = 'admin' \
                 ORDER BY created_at, id LIMIT 1",
            )
            .fetch_optional(pool)
            .await?
        }
    };
    found.ok_or_else(|| match email {
        Some(_) => "--owner: no account has that address".into(),
        None => "there is no administrator yet: server admin-access makes the first".into(),
    })
}

/// The account whose working token `token` is, if any.
async fn holder(pool: &PgPool, token: &str) -> Option<String> {
    let verified = PgServiceTokens::new(pool.clone())
        .verify(token.trim())
        .await;
    verified.ok().flatten().map(|p| p.service_account_id)
}

/// Exactly `policies` attached to the account.
async fn attach(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    id: &str,
    policies: &[String],
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM iam_attachments \
         WHERE principal_kind = 'service_account' AND principal_id = $1::uuid",
    )
    .bind(id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO iam_attachments (principal_kind, principal_id, policy) \
         SELECT 'service_account', $1::uuid, p FROM unnest($2::text[]) AS p",
    )
    .bind(id)
    .bind(policies)
    .execute(&mut **tx)
    .await?;
    Ok(())
}
