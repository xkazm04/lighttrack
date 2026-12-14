//! Number and time formatting for the viewer. One place, so a ratio is always a percent with the
//! same precision and an absent value is always the same em dash rather than a `0`.

use chrono::{DateTime, Utc};

/// What every view prints for a value nobody measured. Never `0`: an absent cost or latency that
/// rendered as zero would be a measurement nobody took.
pub(crate) const ABSENT: &str = "—";

pub(crate) fn pct(x: f64) -> String {
    format!("{:.0}%", x * 100.0)
}

pub(crate) fn score(x: f64) -> String {
    format!("{x:.2}")
}

pub(crate) fn kappa(x: f64) -> String {
    format!("{x:.3}")
}

/// Milliseconds at the precision a reader compares them at: `840 ms`, `9.6 s`, `2.1 min`.
pub(crate) fn ms(v: u64) -> String {
    match v {
        0..=999 => format!("{v} ms"),
        1_000..=59_999 => format!("{:.1} s", v as f64 / 1000.0),
        _ => format!("{:.1} min", v as f64 / 60_000.0),
    }
}

/// Dollars with enough digits that a cheap target is not rounded to `$0.00`.
pub(crate) fn usd(v: f64) -> String {
    if v >= 100.0 {
        format!("${v:.0}")
    } else if v >= 1.0 {
        format!("${v:.2}")
    } else if v >= 0.01 {
        format!("${v:.3}")
    } else {
        format!("${v:.4}")
    }
}

pub(crate) fn tokens(v: u64) -> String {
    match v {
        0..=9_999 => v.to_string(),
        10_000..=999_999 => format!("{:.1}k", v as f64 / 1000.0),
        _ => format!("{:.2}M", v as f64 / 1_000_000.0),
    }
}

pub(crate) fn signed(x: f64) -> String {
    format!("{x:+.2}")
}

/// The machine-readable form for a `<time datetime>` attribute. The one place the viewer formats a
/// bare RFC3339 string: it is display-only, read by a browser, never compared against a stored
/// timestamp (those use the store's fixed-width `fmt_ts`).
pub(crate) fn iso(t: DateTime<Utc>) -> String {
    t.to_rfc3339()
}

/// `2026-12-13 16:33 UTC` — the absolute form, for the `title` and the `datetime` reader.
pub(crate) fn when(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%d %H:%M UTC").to_string()
}

/// `21 h ago` — the form a person scans; the absolute time rides beside it in a tooltip.
pub(crate) fn ago(t: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let s = (now - t).num_seconds();
    match s {
        i64::MIN..=-1 => "just now".into(),
        0..=59 => "just now".into(),
        60..=3_599 => format!("{} min ago", s / 60),
        3_600..=86_399 => format!("{} h ago", s / 3_600),
        86_400..=2_591_999 => format!("{} d ago", s / 86_400),
        _ => t.format("%b %-d, %Y").to_string(),
    }
}

/// An id shortened for display; the full id stays in the `title`. A uuid reads by its first
/// block; a readable id keeps its head and tail, where the distinguishing part usually is.
pub(crate) fn short_id(id: &str) -> String {
    let n = id.chars().count();
    let uuid_like = n == 36 && id.chars().filter(|c| *c == '-').count() == 4;
    if uuid_like {
        return id.chars().take(8).collect();
    }
    if n <= 28 {
        return id.to_string();
    }
    let head: String = id.chars().take(12).collect();
    let tail: String = id.chars().skip(n - 12).collect();
    format!("{head}…{tail}")
}

/// Percent-encode one query value. The viewer builds its own links (and the handler queries it
/// replays), and an id with `&` or `#` in it must not split the query.
pub(crate) fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_costs_keep_their_digits_and_latency_picks_a_unit() {
        assert_eq!(usd(0.0322), "$0.032");
        assert_eq!(usd(0.004), "$0.0040");
        assert_eq!(usd(12.5), "$12.50");
        assert_eq!(ms(840), "840 ms");
        assert_eq!(ms(9598), "9.6 s");
    }

    #[test]
    fn query_values_are_encoded() {
        assert_eq!(enc("a b&c/d"), "a%20b%26c%2Fd");
        assert_eq!(enc("codex/gpt-5.6@low"), "codex%2Fgpt-5.6%40low");
    }
}
