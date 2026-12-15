//! [`Date`]: a UTC calendar day — the unit of every daily bucket.

use std::fmt;
use std::ops::Add;

use super::civil::{self, SECS_PER_DAY};
use super::duration::Duration;
use super::error::ParseError;
use super::fmt::write_year;
use super::timestamp::Timestamp;

/// A proleptic Gregorian day, `-262143-01-01 ..= +262142-12-31` (chrono `NaiveDate`'s range).
/// Displays as `YYYY-MM-DD`, with a sign and more digits outside years 0..=9999.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    /// Days since 1970-01-01.
    day: i64,
}

impl Date {
    pub(crate) const fn from_day(day: i64) -> Date {
        Date { day }
    }

    /// `None` for a day that does not exist or lies outside the range.
    pub const fn from_ymd_opt(year: i32, month: u32, day: u32) -> Option<Date> {
        match civil::day_of(year as i64, month, day) {
            Some(day) => Some(Date { day }),
            None => None,
        }
    }

    /// Parse `YYYY-MM-DD` exactly as chrono's `NaiveDate::parse_from_str(s, "%Y-%m-%d")` did:
    /// fields need no zero padding, a year may carry a sign (and then any number of digits),
    /// whitespace may precede each field, and nothing may follow the day.
    pub fn parse_ymd(s: &str) -> Result<Date, ParseError> {
        super::parse_relaxed::parse_ymd(s)
    }

    pub const fn year(&self) -> i32 {
        civil::civil_from_days(self.day).0 as i32
    }
    pub const fn month(&self) -> u32 {
        civil::civil_from_days(self.day).1
    }
    pub const fn day(&self) -> u32 {
        civil::civil_from_days(self.day).2
    }

    /// The UTC instant at `hour:min:sec` on this day; `None` for a time that does not exist.
    pub const fn and_hms_opt(&self, hour: u32, min: u32, sec: u32) -> Option<Timestamp> {
        match civil::time_of(hour, min, sec, 0) {
            Some(sod) => Some(Timestamp::from_parts(
                self.day * SECS_PER_DAY + sod as i64,
                0,
            )),
            None => None,
        }
    }

    /// `00:00:00Z` on this day: the lower bound of its daily bucket.
    pub const fn start_of_day(&self) -> Timestamp {
        Timestamp::from_parts(self.day * SECS_PER_DAY, 0)
    }

    /// chrono's `NaiveDate + TimeDelta`: whole days only, the duration truncated toward zero
    /// (`+36h` moves one day, `-36h` moves one day back). `None` outside the range.
    pub const fn checked_add_signed(self, rhs: Duration) -> Option<Date> {
        let day = match self.day.checked_add(rhs.num_days()) {
            Some(d) => d,
            None => return None,
        };
        if civil::day_in_range(day) {
            Some(Date { day })
        } else {
            None
        }
    }
}

impl Add<Duration> for Date {
    type Output = Date;
    #[track_caller]
    fn add(self, rhs: Duration) -> Date {
        self.checked_add_signed(rhs)
            .expect("`Date + Duration` overflowed")
    }
}

impl fmt::Debug for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (y, m, d) = civil::civil_from_days(self.day);
        write_year(f, y as i32)?;
        write!(f, "-{m:02}-{d:02}")
    }
}

/// `YYYY-MM-DD` (chrono's `%Y-%m-%d`, which is also its `Display`).
impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}
