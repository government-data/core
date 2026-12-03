//! When a campaign notifies (decision 0098, ruling 5): at its start, then
//! once a day, or every N weeks on a weekday, at a time of its timezone
//! (weekly on Monday by default); optionally after each evaluated cut (the
//! notifier queues those when a cut's numbers arrive) and a reminder N
//! days before its end. Each occasion has a key, so it is queued once.

use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::Invalid;
use crate::schedule::DEFAULT_TIMEZONE;

/// The most weeks between two digests.
const MAX_WEEKS: u8 = 12;
/// The most days before the end a reminder may be.
const MAX_REMINDER_DAYS: u16 = 60;
/// A digest is not sent once it is older than this (the core was down).
const STALE: Duration = Duration::hours(24);

/// How often the digest goes: only at the start, every day, or every
/// `weeks` weeks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Every {
    Once,
    Daily,
    Weekly,
}

/// A campaign's schedule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Schedule {
    pub every: Every,
    /// For `weekly`: every this many weeks (1 to 12).
    #[serde(default = "one")]
    pub weeks: u8,
    /// For `weekly`: the weekday, 1 (Monday) to 7 (Sunday).
    #[serde(default = "one")]
    pub weekday: u8,
    /// The time of day, `HH:MM`, in `timezone`.
    pub time: String,
    /// An IANA timezone.
    #[serde(default = "default_timezone")]
    pub timezone: String,
    /// Also after each evaluated cut while it runs.
    #[serde(default)]
    pub after_cut: bool,
    /// A reminder this many days before the end, if any.
    #[serde(default)]
    pub reminder_days: Option<u16>,
}

fn one() -> u8 {
    1
}

fn default_timezone() -> String {
    DEFAULT_TIMEZONE.to_string()
}

impl Default for Schedule {
    /// Weekly on Monday at 08:00, nothing else.
    fn default() -> Self {
        Self {
            every: Every::Weekly,
            weeks: 1,
            weekday: 1,
            time: "08:00".into(),
            timezone: default_timezone(),
            after_cut: false,
            reminder_days: None,
        }
    }
}

/// What a notification is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Occasion {
    Start,
    Scheduled,
    Cut,
    Reminder,
}

impl Occasion {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Scheduled => "scheduled",
            Self::Cut => "cut",
            Self::Reminder => "reminder",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        [Self::Start, Self::Scheduled, Self::Cut, Self::Reminder]
            .into_iter()
            .find(|o| o.as_str() == raw)
    }
}

/// One notification due: what for, and its key (once per campaign).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Due {
    pub occasion: Occasion,
    pub key: String,
}

/// The key of the notification after cut `cut`.
pub fn cut_key(cut: NaiveDate) -> String {
    format!("cut:{cut}")
}

impl Schedule {
    fn tz(&self) -> Option<Tz> {
        self.timezone.trim().parse().ok()
    }

    fn time_of_day(&self) -> Option<NaiveTime> {
        NaiveTime::parse_from_str(self.time.trim(), "%H:%M").ok()
    }

    /// Checked for a window of `span` days.
    pub(super) fn checked(self, span: i64) -> Result<Self, Invalid> {
        let bad = Invalid("schedule");
        if self.tz().is_none() || self.time_of_day().is_none() {
            return Err(bad);
        }
        if self.every == Every::Weekly
            && (!(1..=MAX_WEEKS).contains(&self.weeks) || !(1..=7).contains(&self.weekday))
        {
            return Err(bad);
        }
        if let Some(days) = self.reminder_days {
            if days == 0 || days > MAX_REMINDER_DAYS || i64::from(days) >= span {
                return Err(bad);
            }
        }
        Ok(Self {
            time: self.time.trim().to_string(),
            timezone: self.timezone.trim().to_string(),
            ..self
        })
    }

    /// `day` at the schedule's time, in its timezone.
    pub fn at(&self, day: NaiveDate) -> DateTime<Utc> {
        let tz = self.tz().unwrap_or(chrono_tz::UTC);
        let local = day.and_time(self.time_of_day().unwrap_or_default());
        tz.from_local_datetime(&local)
            .earliest()
            .map_or_else(|| Utc.from_utc_datetime(&local), |t| t.with_timezone(&Utc))
    }

    /// The local date of `now` in the schedule's timezone.
    pub fn today(&self, now: DateTime<Utc>) -> NaiveDate {
        let tz = self.tz().unwrap_or(chrono_tz::UTC);
        now.with_timezone(&tz).date_naive()
    }

    /// Whether `day` is a digest day after the start, up to the end.
    fn is_digest_day(&self, day: NaiveDate, starts_on: NaiveDate, ends_on: NaiveDate) -> bool {
        if day <= starts_on || day > ends_on {
            return false;
        }
        match self.every {
            Every::Once => false,
            Every::Daily => true,
            Every::Weekly => {
                let wanted = u32::from(self.weekday);
                let ahead = (7 + wanted - starts_on.weekday().number_from_monday()) % 7;
                let first = starts_on + Duration::days(i64::from(ahead));
                let period = 7 * i64::from(self.weeks);
                day >= first && (day - first).num_days() % period == 0
            }
        }
    }

    /// The notifications due at `now` for a campaign of `starts_on` to
    /// `ends_on`, approved at `approved_at`: its start (once it began, at
    /// approval if later), the latest digest and the reminder, each only
    /// when it fell after the approval and less than a day ago; nothing
    /// once the end's day is over. A digest on the reminder's day gives
    /// way to the reminder.
    pub fn due(
        &self,
        starts_on: NaiveDate,
        ends_on: NaiveDate,
        approved_at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Vec<Due> {
        let today = self.today(now);
        if today > ends_on || now < self.at(starts_on) {
            return Vec::new();
        }
        let fresh = |at: DateTime<Utc>| at <= now && at > approved_at && now - at <= STALE;
        let mut out = vec![Due {
            occasion: Occasion::Start,
            key: Occasion::Start.as_str().into(),
        }];
        let reminder = self
            .reminder_days
            .map(|d| ends_on - Duration::days(i64::from(d)))
            .filter(|d| *d > starts_on);
        let digest = [today, today - Duration::days(1)]
            .into_iter()
            .find(|d| self.is_digest_day(*d, starts_on, ends_on) && fresh(self.at(*d)))
            .filter(|d| Some(*d) != reminder);
        if let Some(day) = digest {
            out.push(Due {
                occasion: Occasion::Scheduled,
                key: format!("scheduled:{day}"),
            });
        }
        if reminder.is_some_and(|d| fresh(self.at(d))) {
            out.push(Due {
                occasion: Occasion::Reminder,
                key: Occasion::Reminder.as_str().into(),
            });
        }
        out
    }
}

#[cfg(test)]
#[path = "schedule_tests.rs"]
mod tests;
