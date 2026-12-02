//! The checked e-mail domains (decision 0097): their table, a cut's
//! distinct domains that a `domains` job checks by DNS, and the writes of
//! their outcome, which the job runner fills from its resolver. Rules read
//! the table through `domain_resolves` (`quality_rules_sql`'s writer).

use quality_rules_compile::Compiled;
use quality_rules_sql::{
    email_domain, expr_at, quote_ident, Cut, Engine, Tables, EMAIL_DOMAINS, EMAIL_DOMAINS_COLUMNS,
};
use quality_rules_tree::Expr;

use crate::{Error, Statement};

/// The column a domains read answers.
pub const DOMAIN_COLUMN: &str = "domain";

fn table() -> Result<String, Error> {
    Ok(EMAIL_DOMAINS
        .iter()
        .map(|p| quote_ident(p))
        .collect::<Result<Vec<_>, _>>()?
        .join("."))
}

fn columns() -> Result<String, Error> {
    Ok(EMAIL_DOMAINS_COLUMNS
        .iter()
        .map(|(c, _)| quote_ident(c))
        .collect::<Result<Vec<_>, _>>()?
        .join(", "))
}

/// The table's schema and the table, each of which can run twice.
pub fn domains_install() -> Result<Vec<Statement>, Error> {
    let [catalog, schema, _] = EMAIL_DOMAINS;
    let types = EMAIL_DOMAINS_COLUMNS
        .iter()
        .map(|(c, t)| Ok(format!("{} {}", quote_ident(c)?, t.to_uppercase())))
        .collect::<Result<Vec<_>, Error>>()?;
    Ok(vec![
        Statement {
            sql: format!(
                "CREATE SCHEMA IF NOT EXISTS {}.{}",
                quote_ident(catalog)?,
                quote_ident(schema)?
            ),
        },
        Statement {
            sql: format!(
                "CREATE TABLE IF NOT EXISTS {} ({})",
                table()?,
                types.join(", ")
            ),
        },
    ])
}

/// What a compiled `domain_resolves` rule reads: the expression whose
/// e-mail domain it checks.
pub fn checked_value(rule: &Compiled) -> Option<&Expr> {
    rule.fails.walk().into_iter().find_map(|e| match e {
        Expr::DomainUnresolved(x) => Some(x.as_ref()),
        _ => None,
    })
}

/// The cut's distinct e-mail domains of the values `rules` check, from
/// `relation` (the cut's pinned records), in order, at most `max`: none
/// empty, none longer than a DNS name, none checked with an answer
/// (`resolves` not NULL) in the last `fresh_days` days. One `varchar`
/// column, `domain`; no address ever leaves Trino.
pub fn distinct_domains(
    relation: &str,
    rules: &[&Compiled],
    tables: &Tables,
    cut: &Cut,
    (fresh_days, max): (u32, u64),
) -> Result<Option<Statement>, Error> {
    let mut values = Vec::new();
    for r in rules {
        let Some(x) = checked_value(r) else { continue };
        let sql = expr_at(x, Engine::Trino, tables, cut)
            .map_err(|e| Error::Rule(r.id.clone(), e))?
            .text;
        let one = format!("SELECT {} AS d FROM {relation}", email_domain(&sql));
        if !values.contains(&one) {
            values.push(one);
        }
    }
    if values.is_empty() {
        return Ok(None);
    }
    let domain = quote_ident(DOMAIN_COLUMN)?;
    let resolves = quote_ident(EMAIL_DOMAINS_COLUMNS[1].0)?;
    let checked_at = quote_ident(EMAIL_DOMAINS_COLUMNS[3].0)?;
    Ok(Some(Statement {
        sql: format!(
            "SELECT DISTINCT CAST(d AS VARCHAR) AS {domain} FROM ({}) v \
             WHERE d IS NOT NULL AND d <> '' AND length(d) <= 253 \
             AND d NOT IN (SELECT {domain} FROM {} WHERE {domain} IS NOT NULL \
             AND {resolves} IS NOT NULL \
             AND {checked_at} > current_timestamp - INTERVAL '{fresh_days}' DAY) \
             ORDER BY 1 LIMIT {max}",
            values.join(" UNION "),
            table()?
        ),
    }))
}

/// The table's earlier rows of the domains the placeholder `outcome`
/// holds, removed before they are written again.
pub fn delete_checked(outcome: &str) -> Result<Statement, Error> {
    if !quality::bundle::is_statement_id(outcome) {
        return Err(Error::BadPlaceholder(outcome.to_owned()));
    }
    let domain = quote_ident(DOMAIN_COLUMN)?;
    Ok(Statement {
        sql: format!(
            "DELETE FROM {} WHERE {domain} IN (SELECT {domain} FROM (VALUES {{{{{outcome}}}}}) \
             AS r({}))",
            table()?,
            columns()?
        ),
    })
}

/// The outcome the placeholder `outcome` holds, written.
pub fn insert_checked(outcome: &str) -> Result<Statement, Error> {
    if !quality::bundle::is_statement_id(outcome) {
        return Err(Error::BadPlaceholder(outcome.to_owned()));
    }
    Ok(Statement {
        sql: format!(
            "INSERT INTO {} ({}) VALUES {{{{{outcome}}}}}",
            table()?,
            columns()?
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_and_its_writes_name_the_checked_domains() {
        let install = domains_install().unwrap();
        assert_eq!(
            install[0].sql,
            "CREATE SCHEMA IF NOT EXISTS \"lake\".\"quality_ref\""
        );
        assert_eq!(
            install[1].sql,
            "CREATE TABLE IF NOT EXISTS \"lake\".\"quality_ref\".\"email_domains\" \
             (\"domain\" VARCHAR, \"resolves\" BOOLEAN, \"reason\" VARCHAR, \
             \"checked_at\" TIMESTAMP(6) WITH TIME ZONE)"
        );
        assert_eq!(
            delete_checked("checked").unwrap().sql,
            "DELETE FROM \"lake\".\"quality_ref\".\"email_domains\" WHERE \"domain\" IN \
             (SELECT \"domain\" FROM (VALUES {{checked}}) AS r(\"domain\", \"resolves\", \
             \"reason\", \"checked_at\"))"
        );
        assert_eq!(
            insert_checked("checked").unwrap().sql,
            "INSERT INTO \"lake\".\"quality_ref\".\"email_domains\" \
             (\"domain\", \"resolves\", \"reason\", \"checked_at\") VALUES {{checked}}"
        );
        assert!(insert_checked("x}} OR 1").is_err());
        assert!(delete_checked("").is_err());
    }
}
