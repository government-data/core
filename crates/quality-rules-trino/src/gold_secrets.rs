//! The findings key's table (decision 0090): its one row, written at the
//! install from a placeholder the job runner fills.

use crate::Statement;

/// The findings key's one row, written only while the table has none: the
/// key the entities' hashes depend on is never replaced. `key` names the
/// placeholder the job runner fills with the key as a `varbinary` literal
/// from the run's secrets channel; the key itself is never in the SQL the
/// core signs.
pub fn findings_key_insert(key: &str) -> Result<Statement, crate::Error> {
    if !quality::bundle::is_statement_id(key) {
        return Err(crate::Error::BadPlaceholder(key.to_owned()));
    }
    let table = crate::FINDINGS_KEY;
    Ok(Statement {
        sql: format!(
            "INSERT INTO {table} (\"key\") SELECT {{{{{key}}}}} \
         WHERE NOT EXISTS (SELECT 1 FROM {table})"
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_findings_key_is_written_once_from_a_placeholder() {
        let s = findings_key_insert("findings_key").unwrap().sql;
        assert_eq!(
            s,
            "INSERT INTO \"lake\".\"quality_secrets\".\"findings_key\" (\"key\") \
             SELECT {{findings_key}} WHERE NOT EXISTS \
             (SELECT 1 FROM \"lake\".\"quality_secrets\".\"findings_key\")"
        );
        assert!(findings_key_insert("x}} OR 1").is_err());
    }
}
