//! The relaxed parsers, ported from chrono 0.4.45 (`format/parse.rs` and `format/parsed.rs`, MIT
//! OR Apache-2.0), reduced to the fields they use:
//!
//! * `FromStr for Timestamp` — chrono's `FromStr for DateTime<Utc>`, which is also what its serde
//!   `Deserialize` called, so it is what every JSON timestamp field accepts. Unpadded fields, a
//!   signed year of any length, whitespace between components, `UTC` as an offset, an offset with
//!   no colon, trailing whitespace.
//! * [`parse_ymd`] — chrono's `NaiveDate::parse_from_str(s, "%Y-%m-%d")`.
//!
//! Errors are raised in the order chrono raised them (a field's range is checked as it is read,
//! the calendar only once every field is in), so each input gets chrono's message.

use std::str::FromStr;

use super::civil::{self, SECS_PER_DAY};
use super::date::Date;
use super::error::{
    ParseError, ParseResult, IMPOSSIBLE, INVALID, OUT_OF_RANGE, TOO_LONG, TOO_SHORT,
};
use super::parse::check_offset;
use super::scan;
use super::timestamp::Timestamp;

/// `Item::Numeric` for a year: an optional sign, then any number of digits if signed, else 1–4.
fn year(s: &str) -> ParseResult<(&str, i32)> {
    let s = s.trim_start();
    let (s, v) = if let Some(rest) = s.strip_prefix('-') {
        let (s, v) = scan::number(rest, 1, usize::MAX)?;
        (s, 0i64.checked_sub(v).ok_or(OUT_OF_RANGE)?)
    } else if let Some(rest) = s.strip_prefix('+') {
        scan::number(rest, 1, usize::MAX)?
    } else {
        scan::number(s, 1, 4)?
    };
    Ok((s, i32::try_from(v).map_err(|_| OUT_OF_RANGE)?))
}

/// `Item::Numeric` for a two-digit field, with the setter's range check.
fn field(s: &str, lo: i64, hi: i64) -> ParseResult<(&str, u32)> {
    let (s, v) = scan::number(s.trim_start(), 1, 2)?;
    if !(lo..=hi).contains(&v) {
        return Err(OUT_OF_RANGE);
    }
    Ok((s, v as u32))
}

/// `Item::Literal`.
fn literal<'a>(s: &'a str, lit: &str) -> ParseResult<&'a str> {
    if s.len() < lit.len() {
        return Err(TOO_SHORT);
    }
    s.strip_prefix(lit).ok_or(INVALID)
}

/// `%Y-%m-%d` (and the date half of the relaxed RFC 3339 form, which adds optional whitespace
/// before each `-`).
fn ymd(s: &str, spaces: bool) -> ParseResult<(&str, i32, u32, u32)> {
    fn gap(s: &str, spaces: bool) -> &str {
        if spaces {
            s.trim_start()
        } else {
            s
        }
    }
    let (s, y) = year(s)?;
    let s = literal(gap(s, spaces), "-")?;
    let (s, m) = field(s, 1, 12)?;
    let s = literal(gap(s, spaces), "-")?;
    let (s, d) = field(s, 1, 31)?;
    Ok((s, y, m, d))
}

/// chrono's `NaiveDate::parse_from_str(s, "%Y-%m-%d")`.
pub(crate) fn parse_ymd(s: &str) -> ParseResult<Date> {
    let (rest, y, m, d) = ymd(s, false)?;
    if !rest.is_empty() {
        return Err(TOO_LONG);
    }
    Date::from_ymd_opt(y, m, d).ok_or(OUT_OF_RANGE)
}

/// The fields `parse_rfc3339_relaxed` collects before they are resolved.
struct Fields {
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
    nanosecond: u32,
    offset: i32,
}

fn relaxed(s: &str) -> ParseResult<(&str, Fields)> {
    let (s, year, month, day) = ymd(s, true)?;
    let s = match s.as_bytes().first() {
        Some(b't' | b'T' | b' ') => &s[1..],
        Some(_) => return Err(INVALID),
        None => return Err(TOO_SHORT),
    };
    let (s, hour) = field(s, 0, 23)?;
    let s = literal(s.trim_start(), ":")?;
    let (s, minute) = field(s, 0, 59)?;
    let s = literal(s.trim_start(), ":")?;
    let (s, second) = field(s, 0, 60)?;
    let (s, nanosecond) = match s.strip_prefix('.') {
        Some(frac) => scan::nanosecond(frac)?,
        None => (s, 0),
    };
    let s = s.trim_start();
    let (s, offset) = if s.len() >= 3 && s.as_bytes()[..3].eq_ignore_ascii_case(b"UTC") {
        (&s[3..], 0)
    } else {
        scan::timezone_offset(s, scan::colon_or_space)?
    };
    let fields = Fields {
        year,
        month,
        day,
        hour,
        minute,
        second,
        nanosecond,
        offset,
    };
    Ok((s, fields))
}

/// `Parsed::to_datetime` for these fields: the calendar day, the time of day (`:60` becomes a
/// leap second), the offset's range, then the range of the UTC result.
fn resolve(f: Fields) -> ParseResult<Timestamp> {
    let day = civil::day_of(f.year as i64, f.month, f.day).ok_or(OUT_OF_RANGE)?;
    let (second, leap) = match f.second {
        60 => (59, 1_000_000_000),
        s => (s, 0),
    };
    let nano = leap + f.nanosecond;
    let sod = civil::time_of(f.hour, f.minute, second, nano).ok_or(OUT_OF_RANGE)?;
    let offset = check_offset(f.offset)?;
    let secs = day * SECS_PER_DAY + sod as i64 - offset;
    if !civil::day_in_range(secs.div_euclid(SECS_PER_DAY)) {
        return Err(IMPOSSIBLE);
    }
    Ok(Timestamp::from_parts(secs, nano))
}

/// What chrono's `str::parse::<DateTime<Utc>>()` and serde accepted.
impl FromStr for Timestamp {
    type Err = ParseError;

    fn from_str(s: &str) -> Result<Timestamp, ParseError> {
        let (rest, fields) = relaxed(s)?;
        if !rest.trim_start().is_empty() {
            return Err(TOO_LONG);
        }
        resolve(fields)
    }
}
