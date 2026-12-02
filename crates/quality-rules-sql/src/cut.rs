//! The cut's date as a literal (decision 0090, ruling 52): a job's bundle
//! is complete SQL with nothing bound, so the cut is written into it as
//! `DATE 'YYYY-MM-DD'`, only after it is checked to be a real calendar day.

use super::Error;

/// A checked cut date: `YYYY-MM-DD`, a day that exists (leap years
/// included), from year 0001.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Cut(String);

impl Cut {
    /// `text` as a cut, or [`Error::BadDate`].
    pub fn parse(text: &str) -> Result<Self, Error> {
        if is_day(text) {
            Ok(Self(text.to_owned()))
        } else {
            Err(Error::BadDate(text.to_owned()))
        }
    }

    /// The date as `YYYY-MM-DD`.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The date as a SQL literal, the same text on both engines.
    pub fn literal(&self) -> String {
        format!("DATE '{}'", self.0)
    }

    /// The day `days` before this one, by the calendar (decision 0100):
    /// a window's first day, computed from the cut and never the clock.
    /// `None` before year 1.
    pub fn days_before(&self, days: u32) -> Option<Self> {
        let b = self.0.as_bytes();
        let (y, m, d) = (digits(&b[..4])?, digits(&b[5..7])?, digits(&b[8..])?);
        let n = days_from_civil(i64::from(y), i64::from(m), i64::from(d)) - i64::from(days);
        let (y, m, d) = civil_from_days(n);
        (y >= 1).then(|| Self(format!("{y:04}-{m:02}-{d:02}")))
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (H. Hinnant's
/// algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of a day count since 1970-01-01.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn digits(b: &[u8]) -> Option<u32> {
    b.iter().try_fold(0u32, |n, c| {
        c.is_ascii_digit().then(|| n * 10 + u32::from(c - b'0'))
    })
}

fn is_day(text: &str) -> bool {
    let b = text.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let (Some(y), Some(m), Some(d)) = (digits(&b[..4]), digits(&b[5..7]), digits(&b[8..])) else {
        return false;
    };
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    y >= 1 && (1..=days).contains(&d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_real_day_is_a_date_literal() {
        let c = Cut::parse("2026-10-31").unwrap();
        assert_eq!(c.literal(), "DATE '2026-10-31'");
        assert_eq!(c.as_str(), "2026-10-31");
        assert!(Cut::parse("2024-02-29").is_ok());
        assert!(Cut::parse("2000-02-29").is_ok());
    }

    #[test]
    fn a_window_starts_days_before_by_the_calendar() {
        let before = |c: &str, n| Cut::parse(c).unwrap().days_before(n).map(|c| c.0);
        assert_eq!(before("2026-12-02", 365).as_deref(), Some("2025-12-02"));
        assert_eq!(before("2025-03-01", 1).as_deref(), Some("2025-02-28"));
        assert_eq!(before("2024-03-01", 1).as_deref(), Some("2024-02-29"));
        assert_eq!(before("2025-03-01", 366).as_deref(), Some("2024-02-29"));
        assert_eq!(before("2026-01-01", 1).as_deref(), Some("2025-12-31"));
        assert_eq!(before("2026-10-31", 3660).as_deref(), Some("2016-10-23"));
        assert_eq!(before("2026-10-31", 0).as_deref(), Some("2026-10-31"));
        assert_eq!(before("0001-01-02", 1).as_deref(), Some("0001-01-01"));
        assert_eq!(before("0001-01-01", 1), None);
    }

    #[test]
    fn anything_else_is_refused() {
        for bad in [
            "2026-02-29",
            "1900-02-29",
            "2026-13-01",
            "2026-00-10",
            "2026-04-31",
            "2026-10-00",
            "0000-01-01",
            "2026-1-31",
            "2026/10/31",
            "2026-10-31 ",
            "2026-10-3'",
            "+026-10-31",
            "",
        ] {
            assert_eq!(
                Cut::parse(bad),
                Err(Error::BadDate(bad.to_owned())),
                "{bad:?}"
            );
        }
    }
}
