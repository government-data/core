//! The advisors' directory (decision 0098, ruling 1): on the advisors'
//! dataset, each advisor code with its e-mail, office and whether it is
//! active, read at each evaluated cut and handed to the core, which links
//! each person whose e-mail matches to that advisor code. A values read,
//! run as the job's own user: its rows go to the core's values route,
//! never into the report or a log. In pages of [`DIRECTORY_PAGE`] codes,
//! ordered by code.

use quality::mapping::{FieldRole, Mapping};

use crate::cells::Cells;
use crate::icd::role;
use crate::{quoted, Error, Statement};

/// The codes of one page.
pub const DIRECTORY_PAGE: u64 = 1_000;
/// The most pages one evaluate reads: the codes past them are not linked.
pub const DIRECTORY_PAGES: u64 = 10;

/// The columns of a page, as `(name, Trino type)`.
pub const DIRECTORY_COLUMNS: [(&str, &str); 4] = [
    ("advisor", "varchar"),
    ("email", "varchar"),
    ("office", "varchar"),
    ("active", "boolean"),
];

fn trimmed(name: &str) -> Result<String, Error> {
    Ok(format!(
        "NULLIF(trim(BOTH ' ' FROM CAST({} AS VARCHAR)), '')",
        quoted(name)?
    ))
}

/// Page `page` (from 0) of the directory over `silver`, the cut's rows, if
/// the mapping is the advisors' (it marks `advisor_email` and is keyed by
/// the advisor code alone): each code trimmed as a dimension's group is,
/// its e-mail trimmed and in lower case, its office trimmed, and whether
/// it is active (`NULL` without an `active` field).
pub fn advisor_directory(
    silver: &str,
    mapping: &Mapping,
    page: u64,
) -> Result<Option<Statement>, Error> {
    let (Some(email), [key]) = (role(mapping, FieldRole::AdvisorEmail), &mapping.key[..]) else {
        return Ok(None);
    };
    let office = match role(mapping, FieldRole::AdvisorOffice) {
        Some(o) => trimmed(o)?,
        None => "CAST(NULL AS VARCHAR)".into(),
    };
    let active = if role(mapping, FieldRole::Active).is_some() {
        format!("COALESCE({}, FALSE)", Cells::of(mapping, &[])?.active())
    } else {
        "CAST(NULL AS BOOLEAN)".into()
    };
    Ok(Some(Statement {
        sql: format!(
            "SELECT advisor, max(email) AS email, max(office) AS office, \
             bool_or(active) AS active FROM (SELECT {code} AS advisor, lower({mail}) AS email, \
             {office} AS office, {active} AS active FROM {silver}) a \
             WHERE a.advisor IS NOT NULL GROUP BY advisor ORDER BY advisor \
             OFFSET {offset} LIMIT {DIRECTORY_PAGE}",
            code = trimmed(key)?,
            mail = trimmed(email)?,
            offset = page * DIRECTORY_PAGE,
        ),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADVISORS: &str = "dataset: advisors
source: advisors
key: [Code]
fields:
  Code: { column: code, type: text }
  State: { column: state, type: text, roles: [active], active_values: [ACTIVE] }
  Office: { column: office, type: text, roles: [advisor_office] }
  Mail: { column: mail, type: text, roles: [advisor_email] }
";

    const CLIENTS: &str = "dataset: clients
source: clients
key: [Doc]
fields:
  Doc: { column: doc, type: text }
  Advisor: { column: advisor, type: text, roles: [dimension, advisor] }
";

    #[test]
    fn a_page_of_codes_with_their_mail_office_and_state() {
        let a = Mapping::parse(ADVISORS).unwrap();
        let s = advisor_directory("silver_rel", &a, 2).unwrap().unwrap().sql;
        assert!(s.contains("NULLIF(trim(BOTH ' ' FROM CAST(\"Code\" AS VARCHAR)), '') AS advisor"));
        assert!(
            s.contains("lower(NULLIF(trim(BOTH ' ' FROM CAST(\"Mail\" AS VARCHAR)), '')) AS email")
        );
        assert!(s.contains("CAST(\"Office\" AS VARCHAR)), '') AS office, "));
        assert!(s.contains("AS active FROM silver_rel) a"), "{s}");
        assert!(
            s.contains("upper(trim(\"State\")) IN ('ACTIVE')") || s.contains("'ACTIVE'"),
            "{s}"
        );
        assert!(
            s.ends_with("ORDER BY advisor OFFSET 2000 LIMIT 1000"),
            "{s}"
        );
    }

    #[test]
    fn only_the_advisors_dataset_has_one() {
        let c = Mapping::parse(CLIENTS).unwrap();
        assert!(advisor_directory("s", &c, 0).unwrap().is_none());
        let a = Mapping::parse(&ADVISORS.replace(", roles: [active], active_values: [ACTIVE]", ""))
            .unwrap();
        let s = advisor_directory("s", &a, 0).unwrap().unwrap().sql;
        assert!(s.contains("CAST(NULL AS BOOLEAN) AS active"));
    }
}
