//! Proleptic Gregorian calendar arithmetic over days since 1970-01-01, and chrono's range.
//!
//! Day numbers are `i64` throughout. The conversions are Howard Hinnant's `days_from_civil` /
//! `civil_from_days`, exact over the whole range; the golden record and the side-by-side test hold
//! them to chrono's `NaiveDate` at every year in it.

/// chrono's `NaiveDate::MIN` year. Every `Timestamp` and `Date` lies in `MIN_YEAR..=MAX_YEAR`.
pub(crate) const MIN_YEAR: i32 = (i32::MIN >> 13) + 1;
/// chrono's `NaiveDate::MAX` year.
pub(crate) const MAX_YEAR: i32 = (i32::MAX >> 13) - 1;

/// Day number of `MIN_YEAR-01-01`.
pub(crate) const MIN_DAY: i64 = days_from_civil(MIN_YEAR as i64, 1, 1);
/// Day number of `MAX_YEAR-12-31`.
pub(crate) const MAX_DAY: i64 = days_from_civil(MAX_YEAR as i64, 12, 31);

pub(crate) const SECS_PER_DAY: i64 = 86_400;

pub(crate) const fn is_leap(y: i64) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

pub(crate) const fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(y) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date. The caller validates the fields.
pub(crate) const fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `(year, month, day)` of a day number.
pub(crate) const fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// chrono's `NaiveDate::from_ymd_opt`: a real calendar day inside the supported years.
pub(crate) const fn day_of(y: i64, m: u32, d: u32) -> Option<i64> {
    if y < MIN_YEAR as i64 || y > MAX_YEAR as i64 || m < 1 || m > 12 {
        return None;
    }
    if d < 1 || d > days_in_month(y, m) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

pub(crate) const fn day_in_range(day: i64) -> bool {
    day >= MIN_DAY && day <= MAX_DAY
}

/// chrono's `NaiveTime::from_hms_nano_opt`: seconds since midnight, or `None`. A nanosecond value
/// of one billion or more is a leap second and is only valid on a 59th second.
pub(crate) const fn time_of(h: u32, mi: u32, s: u32, nano: u32) -> Option<u32> {
    if h >= 24 || mi >= 60 || s >= 60 || nano >= 2_000_000_000 {
        return None;
    }
    if nano >= 1_000_000_000 && s != 59 {
        return None;
    }
    Some(h * 3_600 + mi * 60 + s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_range_is_chrono_s() {
        assert_eq!((MIN_YEAR, MAX_YEAR), (-262_143, 262_142));
        assert_eq!(civil_from_days(MIN_DAY), (-262_143, 1, 1));
        assert_eq!(civil_from_days(MAX_DAY), (262_142, 12, 31));
        assert_eq!(days_from_civil(1970, 1, 1), 0);
    }

    #[test]
    fn every_day_round_trips_across_four_centuries_and_the_epoch() {
        for z in -146_097 * 2..146_097 * 2 {
            let (y, m, d) = civil_from_days(z);
            assert_eq!(day_of(y, m, d), Some(z), "{y}-{m}-{d}");
        }
    }
}
