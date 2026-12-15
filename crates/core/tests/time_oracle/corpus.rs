//! The inputs the oracle runs chrono on. Outputs are never written here: they come from chrono, so
//! a wrong expectation cannot be typed in by hand.

use chrono::{DateTime, NaiveDate, TimeDelta, Utc};

/// SplitMix64: deterministic, dependency-free, good enough to spread instants over a range.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in `lo..=hi` (no modulo bias worth caring about at these widths).
    pub fn range(&mut self, lo: i64, hi: i64) -> i64 {
        let span = (hi as i128 - lo as i128 + 1) as u128;
        (lo as i128 + (self.next_u64() as u128 % span) as i128) as i64
    }
    /// A sub-second part drawn from the shapes the formats care about: none, millisecond-only,
    /// microsecond-only, or a full nanosecond value.
    pub fn nanos(&mut self) -> u32 {
        match self.range(0, 3) {
            0 => 0,
            1 => self.range(0, 999) as u32 * 1_000_000,
            2 => self.range(0, 999_999) as u32 * 1_000,
            _ => self.range(0, 999_999_999) as u32,
        }
    }
}

fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32, nano: u32) -> DateTime<Utc> {
    NaiveDate::from_ymd_opt(y, mo, d)
        .and_then(|d| d.and_hms_nano_opt(h, mi, s, nano))
        .map(|n| n.and_utc())
        .unwrap_or_else(|| panic!("bad corpus instant {y}-{mo}-{d} {h}:{mi}:{s}.{nano}"))
}

/// Named instants: every edge the brief lists, then a seeded spread.
pub fn instants() -> Vec<(String, DateTime<Utc>)> {
    let mut v: Vec<(String, DateTime<Utc>)> = vec![
        ("epoch".into(), DateTime::UNIX_EPOCH),
        ("epoch_plus_1ns".into(), at(1970, 1, 1, 0, 0, 0, 1)),
        (
            "epoch_minus_1ns".into(),
            at(1969, 12, 31, 23, 59, 59, 999_999_999),
        ),
        ("epoch_minus_1s".into(), at(1969, 12, 31, 23, 59, 59, 0)),
        (
            "epoch_minus_half_s".into(),
            at(1969, 12, 31, 23, 59, 59, 500_000_000),
        ),
        ("before_1970".into(), at(1960, 3, 1, 12, 0, 0, 123_000_000)),
        ("year_1".into(), at(1, 1, 1, 0, 0, 0, 0)),
        ("year_0".into(), at(0, 1, 1, 0, 0, 0, 0)),
        (
            "year_minus_1_end".into(),
            at(-1, 12, 31, 23, 59, 59, 999_999_999),
        ),
        ("year_999".into(), at(999, 6, 15, 8, 30, 0, 0)),
        (
            "i64_nanos_min".into(),
            DateTime::from_timestamp_nanos(i64::MIN),
        ),
        (
            "i64_nanos_max".into(),
            DateTime::from_timestamp_nanos(i64::MAX),
        ),
        (
            "i64_nanos_max_plus_1ns".into(),
            DateTime::from_timestamp_nanos(i64::MAX) + TimeDelta::nanoseconds(1),
        ),
        ("y2k".into(), at(2000, 1, 1, 0, 0, 0, 0)),
        ("leap_day_2000".into(), at(2000, 2, 29, 12, 0, 0, 0)),
        (
            "leap_day_2024_end".into(),
            at(2024, 2, 29, 23, 59, 59, 999_999_999),
        ),
        ("not_leap_1900".into(), at(1900, 2, 28, 23, 59, 59, 0)),
        ("not_leap_2100".into(), at(2100, 3, 1, 0, 0, 0, 0)),
        ("doc_example".into(), at(2026, 5, 31, 0, 7, 14, 110_948_400)),
        ("sub_micro".into(), at(2026, 6, 21, 12, 32, 32, 123_456_789)),
        ("one_ns".into(), at(2026, 1, 1, 0, 0, 0, 1)),
        (
            "last_ns_of_second".into(),
            at(2026, 1, 1, 0, 0, 0, 999_999_999),
        ),
        ("whole_seconds".into(), at(2026, 1, 1, 0, 0, 0, 0)),
        ("millis_only".into(), at(2026, 7, 4, 9, 5, 3, 123_000_000)),
        (
            "millis_trailing_zeros".into(),
            at(2026, 7, 4, 9, 5, 3, 100_000_000),
        ),
        ("one_milli".into(), at(2026, 7, 4, 9, 5, 3, 1_000_000)),
        ("micros_only".into(), at(2026, 7, 4, 9, 5, 3, 123_456_000)),
        ("one_micro".into(), at(2026, 7, 4, 9, 5, 3, 1_000)),
        (
            "micros_trailing_zero".into(),
            at(2026, 7, 4, 9, 5, 3, 120_000_000 + 10_000),
        ),
        ("month_end_jan".into(), at(2026, 1, 31, 23, 59, 59, 0)),
        ("month_end_feb".into(), at(2026, 2, 28, 23, 59, 59, 0)),
        ("year_end".into(), at(2026, 12, 31, 23, 59, 59, 999_999_999)),
        ("single_digit_month_day".into(), at(2026, 3, 5, 7, 8, 9, 0)),
        (
            "far_future_9999".into(),
            at(9999, 12, 31, 23, 59, 59, 999_999_999),
        ),
        ("jiff_max".into(), at(9999, 12, 30, 22, 0, 0, 999_999_999)),
        ("year_10000".into(), at(10000, 1, 1, 0, 0, 0, 0)),
        ("year_99999".into(), at(99999, 6, 1, 0, 0, 0, 0)),
        ("min_utc".into(), DateTime::<Utc>::MIN_UTC),
        ("max_utc".into(), DateTime::<Utc>::MAX_UTC),
        (
            "leap_second".into(),
            at(2016, 12, 31, 23, 59, 59, 1_000_000_000),
        ),
        (
            "leap_second_half".into(),
            at(2016, 12, 31, 23, 59, 59, 1_500_000_000),
        ),
        (
            "leap_second_last_ns".into(),
            at(2016, 12, 31, 23, 59, 59, 1_999_999_999),
        ),
        (
            "leap_second_millis".into(),
            at(2026, 3, 1, 12, 34, 59, 1_250_000_000),
        ),
        (
            "leap_second_before_1970".into(),
            at(1969, 12, 31, 23, 59, 59, 1_000_000_001),
        ),
    ];

    let mut rng = Rng::new(0x5EED_0001);
    let (min, max) = (
        DateTime::<Utc>::MIN_UTC.timestamp(),
        DateTime::<Utc>::MAX_UTC.timestamp(),
    );
    let ranges: [(&str, i64, i64, usize); 3] = [
        ("era", 0, 4_102_444_800, 120),               // 1970 ..= 2100
        ("i64ns", -9_223_372_036, 9_223_372_036, 40), // the i64-nanosecond window
        ("wide", min, max, 40),
    ];
    for (tag, lo, hi, n) in ranges {
        for i in 0..n {
            let secs = rng.range(lo, hi);
            let nanos = rng.nanos();
            let t = DateTime::from_timestamp(secs, nanos).expect("in range");
            v.push((format!("rand_{tag}_{i}"), t));
        }
    }
    for i in 0..20 {
        // A leap second can sit on any minute's 59th second.
        let minute = rng.range(-30_000_000, 70_000_000);
        let secs = minute * 60 + 59;
        let nanos = 1_000_000_000 + rng.range(0, 999_999_999) as u32;
        let t = DateTime::from_timestamp(secs, nanos).expect("leap in range");
        v.push((format!("rand_leap_{i}"), t));
    }
    v
}

/// The `.format("%…")` strings the code uses, one per call site family.
pub const FORMATS: &[&str] = &[
    "%Y-%m-%d",
    "%Y-%m-%d %H:%M UTC",
    "%b %-d, %Y",
    "%Y%m%dT%H%M%SZ",
];
