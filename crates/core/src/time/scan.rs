//! Scanning primitives for the parsers, ported from chrono 0.4.45 (`format/scan.rs`, MIT OR
//! Apache-2.0). Each returns the unconsumed rest of the input and the value.

use super::error::{ParseResult, INVALID, OUT_OF_RANGE, TOO_SHORT};

/// At least `min` and at most `max` ASCII digits as a non-negative integer.
pub(crate) fn number(s: &str, min: usize, max: usize) -> ParseResult<(&str, i64)> {
    let bytes = s.as_bytes();
    if bytes.len() < min {
        return Err(TOO_SHORT);
    }
    let mut n = 0i64;
    for (i, c) in bytes.iter().take(max).copied().enumerate() {
        if !c.is_ascii_digit() {
            return if i < min {
                Err(INVALID)
            } else {
                Ok((&s[i..], n))
            };
        }
        n = match n
            .checked_mul(10)
            .and_then(|n| n.checked_add((c - b'0') as i64))
        {
            Some(n) => n,
            None => return Err(OUT_OF_RANGE),
        };
    }
    Ok((&s[max.min(bytes.len())..], n))
}

/// A fraction's digits (after the `.`) as nanoseconds; digits past the ninth are skipped.
pub(crate) fn nanosecond(s: &str) -> ParseResult<(&str, u32)> {
    const SCALE: [u32; 10] = [
        0,
        100_000_000,
        10_000_000,
        1_000_000,
        100_000,
        10_000,
        1_000,
        100,
        10,
        1,
    ];
    let origlen = s.len();
    let (s, v) = number(s, 1, 9)?;
    let consumed = origlen - s.len();
    let v = (v as u32)
        .checked_mul(SCALE[consumed])
        .ok_or(OUT_OF_RANGE)?;
    Ok((s.trim_start_matches(|c: char| c.is_ascii_digit()), v))
}

/// One exact byte.
pub(crate) fn char(s: &str, c1: u8) -> ParseResult<&str> {
    match s.as_bytes().first() {
        Some(&c) if c == c1 => Ok(&s[1..]),
        Some(_) => Err(INVALID),
        None => Err(TOO_SHORT),
    }
}

/// Any run of `:` and whitespace, including none.
pub(crate) fn colon_or_space(s: &str) -> ParseResult<&str> {
    Ok(s.trim_start_matches(|c: char| c == ':' || c.is_whitespace()))
}

/// `Z`/`z` (when allowed) or `±hh<sep>mm`, as seconds east of UTC. Both parsers allow the zulu
/// form and U+2212 as a minus sign, and require the minutes.
pub(crate) fn timezone_offset<F>(mut s: &str, mut consume_colon: F) -> ParseResult<(&str, i32)>
where
    F: FnMut(&str) -> ParseResult<&str>,
{
    if let Some(b'Z' | b'z') = s.as_bytes().first() {
        return Ok((&s[1..], 0));
    }
    fn digits(s: &str) -> ParseResult<(u8, u8)> {
        let b = s.as_bytes();
        if b.len() < 2 {
            Err(TOO_SHORT)
        } else {
            Ok((b[0], b[1]))
        }
    }
    let negative = match s.chars().next() {
        Some('+') => {
            s = &s[1..];
            false
        }
        Some('-') => {
            s = &s[1..];
            true
        }
        Some('\u{2212}') => {
            s = &s['\u{2212}'.len_utf8()..];
            true
        }
        Some(_) => return Err(INVALID),
        None => return Err(TOO_SHORT),
    };
    let hours = match digits(s)? {
        (h1 @ b'0'..=b'9', h2 @ b'0'..=b'9') => i32::from((h1 - b'0') * 10 + (h2 - b'0')),
        _ => return Err(INVALID),
    };
    s = &s[2..];
    s = consume_colon(s)?;
    let minutes = match digits(s)? {
        (m1 @ b'0'..=b'5', m2 @ b'0'..=b'9') => i32::from((m1 - b'0') * 10 + (m2 - b'0')),
        (b'6'..=b'9', b'0'..=b'9') => return Err(OUT_OF_RANGE),
        _ => return Err(INVALID),
    };
    s = &s[2..];
    let seconds = hours * 3_600 + minutes * 60;
    Ok((s, if negative { -seconds } else { seconds }))
}
