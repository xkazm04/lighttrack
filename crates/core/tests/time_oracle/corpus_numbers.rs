//! Integer inputs: duration constructors and operands, `(secs, nanos)` pairs, epoch integers and
//! civil fields, each on and around the bound where chrono's answer changes.

use chrono::{DateTime, TimeDelta, Utc};

use crate::corpus::Rng;

/// Durations by constructor: (unit, value). Values sit on and either side of chrono's bounds.
pub fn duration_ctors() -> Vec<(&'static str, i64)> {
    let ms_max_s = i64::MAX / 1000;
    let values = [
        0,
        1,
        -1,
        59,
        -59,
        3_600,
        86_399,
        -86_401,
        i64::MAX,
        i64::MIN,
        -i64::MAX,
        ms_max_s,
        ms_max_s + 1,
        -ms_max_s,
        -ms_max_s - 1,
        ms_max_s / 60,
        ms_max_s / 60 + 1,
        ms_max_s / 3_600,
        ms_max_s / 3_600 + 1,
        ms_max_s / 86_400,
        ms_max_s / 86_400 + 1,
        -(ms_max_s / 86_400) - 1,
        i64::MAX / 1_000_000,
        1_500,
        -1_500,
        999_999_999,
        -1_000_000_001,
    ];
    let units = [
        "days",
        "hours",
        "minutes",
        "seconds",
        "milliseconds",
        "microseconds",
        "nanoseconds",
    ];
    let mut out = Vec::new();
    for u in units {
        for v in values {
            out.push((u, v));
        }
    }
    out
}

/// Durations used as arithmetic operands.
pub fn operand_durations() -> Vec<TimeDelta> {
    let mut v = vec![
        TimeDelta::zero(),
        TimeDelta::nanoseconds(1),
        TimeDelta::nanoseconds(-1),
        TimeDelta::milliseconds(1),
        TimeDelta::milliseconds(-1),
        TimeDelta::seconds(1),
        TimeDelta::seconds(-1),
        TimeDelta::nanoseconds(999_999_999),
        TimeDelta::nanoseconds(-999_999_999),
        TimeDelta::milliseconds(1_500),
        TimeDelta::milliseconds(-1_500),
        TimeDelta::nanoseconds(500_000_000),
        TimeDelta::nanoseconds(-500_000_000),
        TimeDelta::seconds(59),
        TimeDelta::minutes(1),
        TimeDelta::hours(1),
        TimeDelta::hours(-1),
        TimeDelta::hours(36),
        TimeDelta::hours(-36),
        TimeDelta::days(1),
        TimeDelta::days(-1),
        TimeDelta::days(7),
        TimeDelta::days(-30),
        TimeDelta::days(365),
        TimeDelta::days(-366),
        TimeDelta::days(3_652_425),
        TimeDelta::days(-3_652_425),
        TimeDelta::MAX,
        TimeDelta::MIN,
    ];
    let mut rng = Rng::new(0x5EED_0002);
    for _ in 0..12 {
        let s = rng.range(-10_000_000_000, 10_000_000_000);
        v.push(TimeDelta::new(s, rng.nanos()).expect("in range"));
    }
    v
}

/// `(secs, nanos)` pairs for `from_timestamp`, on and around every validity edge.
pub fn timestamp_parts() -> Vec<(i64, u32)> {
    let (min, max) = (
        DateTime::<Utc>::MIN_UTC.timestamp(),
        DateTime::<Utc>::MAX_UTC.timestamp(),
    );
    vec![
        (0, 0),
        (0, 999_999_999),
        (0, 1_000_000_000),
        (59, 1_000_000_000),
        (59, 1_999_999_999),
        (59, 2_000_000_000),
        (-1, 1_500_000_000),
        (-61, 1_000_000_000),
        (60, 1_000_000_000),
        (min, 0),
        (min - 1, 999_999_999),
        (max, 999_999_999),
        (max + 1, 0),
        (i64::MAX, 0),
        (i64::MIN, 0),
        (253_402_300_799, 0),
        (253_402_300_800, 0),
    ]
}

/// Millisecond and nanosecond epochs for the integer constructors.
pub fn epoch_integers() -> Vec<i64> {
    let max_ms = DateTime::<Utc>::MAX_UTC.timestamp_millis();
    let min_ms = DateTime::<Utc>::MIN_UTC.timestamp_millis();
    vec![
        0,
        1,
        -1,
        999,
        -999,
        1_000,
        -1_001,
        1_780_000_000_123,
        -62_135_596_800_000,
        max_ms,
        max_ms + 1,
        min_ms,
        min_ms - 1,
        i64::MAX,
        i64::MIN,
    ]
}

/// `(y, m, d, h, mi, s)` for `with_ymd_and_hms` and `NaiveDate::from_ymd_opt`.
pub fn civil_inputs() -> Vec<(i32, u32, u32, u32, u32, u32)> {
    vec![
        (2026, 5, 31, 0, 7, 14),
        (2026, 2, 29, 0, 0, 0),
        (2024, 2, 29, 23, 59, 59),
        (2026, 12, 31, 23, 59, 60),
        (2026, 12, 31, 24, 0, 0),
        (2026, 12, 31, 23, 60, 0),
        (2026, 13, 1, 0, 0, 0),
        (2026, 0, 1, 0, 0, 0),
        (2026, 1, 0, 0, 0, 0),
        (2026, 4, 31, 0, 0, 0),
        (0, 1, 1, 0, 0, 0),
        (-262_143, 1, 1, 0, 0, 0),
        (-262_144, 12, 31, 0, 0, 0),
        (262_142, 12, 31, 23, 59, 59),
        (262_143, 1, 1, 0, 0, 0),
        (1969, 12, 31, 23, 59, 59),
        (i32::MAX, 1, 1, 0, 0, 0),
        (i32::MIN, 1, 1, 0, 0, 0),
    ]
}
