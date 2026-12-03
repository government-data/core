//! Campaigns (decision 0098, point 8 and rulings 5 to 7): for a window, a
//! set of rules over some datasets and some advisors, with a goal and a
//! schedule of e-mails to each advisor. A campaign is a draft until a
//! steward approves it; then it selects and notifies, and never changes a
//! rule or an evaluation.
//!
//! This module holds the definition and its checks; [`schedule`] says
//! when it notifies, [`store`] keeps it.

pub mod accounts;
pub mod digest;
pub mod invite;
pub mod notify;
pub mod progress;
pub mod schedule;
pub mod sender;
pub mod store;
pub mod targets;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

pub use schedule::{Every, Schedule};

/// The longest name, in characters.
const MAX_NAME: usize = 120;
/// The longest dataset, rule, field, code or office, in characters.
const MAX_ITEM: usize = 128;
/// The most datasets a campaign covers.
const MAX_DATASETS: usize = 50;
/// The most advisors a list names.
const MAX_ADVISORS: usize = 5_000;
/// The longest window, in days.
const MAX_DAYS: i64 = 366;

/// The rule dimensions a campaign can choose (the rules' `dimension`).
pub const DIMENSIONS: [&str; 6] = [
    "completeness",
    "consistency",
    "accuracy",
    "validity",
    "timeliness",
    "uniqueness",
];

/// Which rules a campaign follows: its datasets' rules marked
/// `campaign: true` (decision 0105), of some dimensions, or of every one
/// when none is chosen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RuleScope {
    Marked {
        #[serde(default)]
        dimensions: Vec<String>,
    },
}

/// Which advisors it targets: all, those of one office, or a list of codes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AdvisorScope {
    All,
    Office { office: String },
    List { advisors: Vec<String> },
}

/// What a campaign aims at, per advisor: close `target` % of the findings
/// open at its start, or reach a score of at least `target`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Goal {
    ClosePercent { target: f64 },
    ScoreAtLeast { target: f64 },
}

impl Goal {
    pub fn target(self) -> f64 {
        match self {
            Self::ClosePercent { target } | Self::ScoreAtLeast { target } => target,
        }
    }

    /// Its kind as stored and written to gold.
    pub fn kind(self) -> &'static str {
        match self {
            Self::ClosePercent { .. } => "close_percent",
            Self::ScoreAtLeast { .. } => "score_at_least",
        }
    }
}

/// A campaign as it is drafted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Campaign {
    /// Its name, as the advisors' e-mails and the dashboards' filter say it.
    pub name: String,
    /// Its name in English, shown instead to whoever reads in English; none:
    /// the name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_en: Option<String>,
    pub datasets: Vec<String>,
    pub rules: RuleScope,
    pub advisors: AdvisorScope,
    #[schema(value_type = String, format = Date)]
    pub starts_on: NaiveDate,
    #[schema(value_type = String, format = Date)]
    pub ends_on: NaiveDate,
    pub goal: Goal,
    pub schedule: Schedule,
}

/// Why a campaign cannot be saved: the field at fault.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Invalid(pub &'static str);

/// One item: trimmed, 1 to [`MAX_ITEM`] characters.
fn item(raw: &str) -> Option<String> {
    let t = raw.trim();
    (!t.is_empty() && t.chars().count() <= MAX_ITEM).then(|| t.to_string())
}

/// Items, each once, sorted; at least one and at most `max`.
fn items(raw: &[String], max: usize, field: &'static str) -> Result<Vec<String>, Invalid> {
    if raw.is_empty() || raw.len() > max {
        return Err(Invalid(field));
    }
    let mut out: Vec<String> = raw
        .iter()
        .map(|r| item(r))
        .collect::<Option<_>>()
        .ok_or(Invalid(field))?;
    out.sort();
    out.dedup();
    Ok(out)
}

impl Campaign {
    /// The campaign trimmed and checked, or the first field at fault.
    pub fn checked(self) -> Result<Self, Invalid> {
        let name = self.name.trim().to_string();
        if name.is_empty() || name.chars().count() > MAX_NAME {
            return Err(Invalid("name"));
        }
        let name_en = self
            .name_en
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_string);
        if name_en
            .as_ref()
            .is_some_and(|n| n.chars().count() > MAX_NAME)
        {
            return Err(Invalid("name_en"));
        }
        let datasets = items(&self.datasets, MAX_DATASETS, "datasets")?;
        let rules = match self.rules {
            RuleScope::Marked { dimensions } => {
                let mut dimensions: Vec<String> =
                    dimensions.iter().map(|d| d.trim().to_string()).collect();
                dimensions.sort();
                dimensions.dedup();
                if !dimensions.iter().all(|d| DIMENSIONS.contains(&d.as_str())) {
                    return Err(Invalid("rules"));
                }
                RuleScope::Marked { dimensions }
            }
        };
        let advisors = match self.advisors {
            AdvisorScope::All => AdvisorScope::All,
            AdvisorScope::Office { office } => AdvisorScope::Office {
                office: item(&office).ok_or(Invalid("advisors"))?,
            },
            AdvisorScope::List { advisors } => AdvisorScope::List {
                advisors: items(&advisors, MAX_ADVISORS, "advisors")?,
            },
        };
        let days = (self.ends_on - self.starts_on).num_days();
        if !(0..=MAX_DAYS).contains(&days) {
            return Err(Invalid("ends_on"));
        }
        let target = self.goal.target();
        if !(target.is_finite() && target > 0.0 && target <= 100.0) {
            return Err(Invalid("goal"));
        }
        let schedule = self.schedule.checked(days)?;
        Ok(Self {
            name,
            name_en,
            datasets,
            rules,
            advisors,
            goal: self.goal,
            schedule,
            ..self
        })
    }

    /// Whether a rule of one of its datasets, `marked` for campaigns or
    /// not, of `dimension`, is one the campaign follows.
    pub fn follows(&self, marked: bool, dimension: &str) -> bool {
        match &self.rules {
            RuleScope::Marked { dimensions } => {
                marked && (dimensions.is_empty() || dimensions.iter().any(|d| d == dimension))
            }
        }
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
