//! The advisors a campaign targets, from the advisors' directory
//! (`quality.advisors`, decision 0098 ruling 1): all, an office's, or a
//! list of codes. Each one is notified at its directory e-mail, or listed
//! as not notified with why: no e-mail, inactive, or a code the directory
//! does not know. Never silently left out.

use std::collections::{BTreeMap, BTreeSet};

use sqlx::PgPool;

use super::AdvisorScope;

/// Why an advisor is not notified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreachable {
    /// The directory has no e-mail for it.
    NoEmail,
    /// The directory says it is not active.
    Inactive,
    /// The directory does not know the code.
    Unknown,
}

impl Unreachable {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoEmail => "no_email",
            Self::Inactive => "inactive",
            Self::Unknown => "unknown",
        }
    }
}

/// A targeted advisor: its code and, if it can be notified, its e-mail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub advisor: String,
    pub reach: Result<String, Unreachable>,
}

/// The directory's row: code, e-mail, office, state.
type Row = (String, Option<String>, Option<String>, Option<bool>);

fn reach(email: Option<String>, active: Option<bool>) -> Result<String, Unreachable> {
    if active == Some(false) {
        return Err(Unreachable::Inactive);
    }
    email
        .map(|e| e.trim().to_lowercase())
        .filter(|e| !e.is_empty())
        .ok_or(Unreachable::NoEmail)
}

/// The targets of `scope` among the directory's `rows`, by code.
pub fn select(scope: &AdvisorScope, rows: Vec<Row>) -> Vec<Target> {
    let by_code: BTreeMap<String, Row> = rows.into_iter().map(|r| (r.0.clone(), r)).collect();
    let row = |(code, email, _, active): Row| Target {
        advisor: code,
        reach: reach(email, active),
    };
    match scope {
        AdvisorScope::All => by_code.into_values().map(row).collect(),
        AdvisorScope::Office { office } => by_code
            .into_values()
            .filter(|r| r.2.as_deref() == Some(office.as_str()))
            .map(row)
            .collect(),
        AdvisorScope::List { advisors } => advisors
            .iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|code| match by_code.get(code) {
                Some(r) => row(r.clone()),
                None => Target {
                    advisor: code.clone(),
                    reach: Err(Unreachable::Unknown),
                },
            })
            .collect(),
    }
}

/// The targets of `scope` in the directory now, by code.
pub async fn targets(pool: &PgPool, scope: &AdvisorScope) -> Result<Vec<Target>, sqlx::Error> {
    let rows: Vec<Row> =
        sqlx::query_as("SELECT code, email, office, active FROM quality.advisors ORDER BY code")
            .fetch_all(pool)
            .await?;
    Ok(select(scope, rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<Row> {
        let r = |c: &str, e: Option<&str>, o: &str, a: Option<bool>| {
            (c.to_string(), e.map(str::to_string), Some(o.to_string()), a)
        };
        vec![
            r("5001", Some(" A@Example.com"), "101", Some(true)),
            r("5002", None, "101", Some(true)),
            r("5003", Some("c@example.com"), "102", Some(false)),
            r("5004", Some("d@example.com"), "102", None),
        ]
    }

    #[test]
    fn all_an_office_or_a_list_each_reachable_or_why_not() {
        let all = select(&AdvisorScope::All, rows());
        let reach: Vec<_> = all.iter().map(|t| t.reach.clone()).collect();
        assert_eq!(
            reach,
            [
                Ok("a@example.com".to_string()),
                Err(Unreachable::NoEmail),
                Err(Unreachable::Inactive),
                Ok("d@example.com".to_string()),
            ]
        );
        let office = select(
            &AdvisorScope::Office {
                office: "101".into(),
            },
            rows(),
        );
        assert_eq!(office.len(), 2);
        let list = select(
            &AdvisorScope::List {
                advisors: vec!["5004".into(), "9999".into()],
            },
            rows(),
        );
        assert_eq!(list[0].reach, Ok("d@example.com".into()));
        assert_eq!(list[1].reach, Err(Unreachable::Unknown));
        assert_eq!(Unreachable::Unknown.as_str(), "unknown");
    }
}
