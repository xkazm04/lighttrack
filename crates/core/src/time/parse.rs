//! The strict RFC 3339 parser, ported from chrono 0.4.45's `parse_rfc3339` (MIT OR Apache-2.0):
//! what `DateTime::parse_from_rfc3339` accepted, with the same instant and the same error.
//!
//! Four-digit year, two-digit fields, `T`, `t` or a space between date and time, an optional
//! fraction of any length (digits past the ninth are dropped), `:60` as a leap second, and `Z`,
//! `z` or `±hh:mm` up to `±23:59` (U+2212 accepted as the minus sign).

use super::civil::{self, SECS_PER_DAY};
use super::error::{ParseResult, INVALID, OUT_OF_RANGE, TOO_LONG, TOO_SHORT};
use super::scan;
use super::timestamp::Timestamp;

fn digit(bytes: &[u8], index: usize) -> ParseResult<u8> {
    match bytes[index] {
        c @ b'0'..=b'9' => Ok(c - b'0'),
        _ => Err(INVALID),
    }
}

/// Seconds east of UTC must be strictly inside one day, as chrono's `FixedOffset::east_opt`.
pub(crate) fn check_offset(offset: i32) -> ParseResult<i64> {
    if -86_400 < offset && offset < 86_400 {
        Ok(offset as i64)
    } else {
        Err(OUT_OF_RANGE)
    }
}

impl Timestamp {
    /// Parse an RFC 3339 timestamp in any offset to the instant it names, exactly as chrono's
    /// `DateTime::parse_from_rfc3339(s)?.with_timezone(&Utc)`.
    pub fn parse_from_rfc3339(s: &str) -> Result<Timestamp, super::ParseError> {
        let bytes = s.as_bytes();
        if bytes.len() < 19 {
            return Err(TOO_SHORT);
        }
        let year = digit(bytes, 0)? as i64 * 1_000
            + digit(bytes, 1)? as i64 * 100
            + digit(bytes, 2)? as i64 * 10
            + digit(bytes, 3)? as i64;
        if bytes[4] != b'-' {
            return Err(INVALID);
        }
        let month = digit(bytes, 5)? as u32 * 10 + digit(bytes, 6)? as u32;
        if bytes[7] != b'-' {
            return Err(INVALID);
        }
        let mday = digit(bytes, 8)? as u32 * 10 + digit(bytes, 9)? as u32;
        let day = civil::day_of(year, month, mday).ok_or(OUT_OF_RANGE)?;
        if !matches!(bytes[10], b't' | b'T' | b' ') {
            return Err(INVALID);
        }
        let hour = digit(bytes, 11)? as u32 * 10 + digit(bytes, 12)? as u32;
        if bytes[13] != b':' {
            return Err(INVALID);
        }
        let min = digit(bytes, 14)? as u32 * 10 + digit(bytes, 15)? as u32;
        if bytes[16] != b':' {
            return Err(INVALID);
        }
        let sec = digit(bytes, 17)? as u32 * 10 + digit(bytes, 18)? as u32;
        let (sec, extra_nanos) = match sec {
            60 => (59, 1_000_000_000),
            _ => (sec, 0),
        };
        let (rest, nano) = if bytes.get(19) == Some(&b'.') {
            let (rest, n) = scan::nanosecond(&s[20..])?;
            (rest, extra_nanos + n)
        } else {
            (&s[19..], extra_nanos)
        };
        let sod = civil::time_of(hour, min, sec, nano).ok_or(OUT_OF_RANGE)?;
        let (rest, offset) = scan::timezone_offset(rest, |s| scan::char(s, b':'))?;
        if !rest.is_empty() {
            return Err(TOO_LONG);
        }
        let offset = check_offset(offset)?;
        // Years 0..=9999 shifted by under a day stay far inside the range.
        Ok(Timestamp::from_parts(
            day * SECS_PER_DAY + sod as i64 - offset,
            nano,
        ))
    }
}
