//! [`Timestamp`]: an instant in UTC with chrono `DateTime<Utc>`'s value space.

use super::civil::{self, SECS_PER_DAY};
use super::date::Date;

/// One instant, always UTC — the time type every LightTrack crate uses.
///
/// Whole Unix seconds plus a nanosecond part below one billion, except inside a leap second, where
/// it runs from one to two billion on a `:59` second (`23:59:60.5` is `23:59:59` + 1.5e9 ns). That is
/// exactly chrono's representation, so the derived ordering, equality and every rendering match
/// what chrono produced for the same instant. Range: `-262143-01-01T00:00:00Z` to
/// `+262142-12-31T23:59:59.999999999Z`.
///
/// The type owns its formats: `Serialize` writes RFC 3339 with 0, 3, 6 or 9 fractional digits and
/// `Z` (chrono's serde), `Deserialize` takes what chrono's `FromStr` took, the JSON Schema is
/// `{"type":"string","format":"date-time"}`, and [`Timestamp::to_storage`] is the fixed-width form
/// the stores compare as strings.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp {
    secs: i64,
    nanos: u32,
}

impl Timestamp {
    /// `1970-01-01T00:00:00Z`.
    pub const UNIX_EPOCH: Timestamp = Timestamp { secs: 0, nanos: 0 };
    /// The earliest instant, `-262143-01-01T00:00:00Z`.
    pub const MIN_UTC: Timestamp = Timestamp {
        secs: civil::MIN_DAY * SECS_PER_DAY,
        nanos: 0,
    };
    /// The latest instant, `+262142-12-31T23:59:59.999999999Z`.
    pub const MAX_UTC: Timestamp = Timestamp {
        secs: civil::MAX_DAY * SECS_PER_DAY + SECS_PER_DAY - 1,
        nanos: 999_999_999,
    };

    /// The current time, from the system clock.
    pub fn now() -> Timestamp {
        Timestamp::from(jiff::Timestamp::now())
    }

    /// From Unix seconds and a nanosecond part; `None` outside the range, for `nanos` of two
    /// billion or more, or for a leap-second value (`nanos` ≥ 1e9) that is not on a `:59` second.
    pub const fn from_timestamp(secs: i64, nanos: u32) -> Option<Timestamp> {
        let day = secs.div_euclid(SECS_PER_DAY);
        if !civil::day_in_range(day) || nanos >= 2_000_000_000 {
            return None;
        }
        if nanos >= 1_000_000_000 && secs.rem_euclid(60) != 59 {
            return None;
        }
        Some(Timestamp { secs, nanos })
    }

    pub const fn from_timestamp_millis(millis: i64) -> Option<Timestamp> {
        let secs = millis.div_euclid(1_000);
        let nanos = millis.rem_euclid(1_000) as u32 * 1_000_000;
        Self::from_timestamp(secs, nanos)
    }

    /// Every `i64` nanosecond count is in range (1677 to 2262).
    pub const fn from_timestamp_nanos(nanos: i64) -> Timestamp {
        let secs = nanos.div_euclid(1_000_000_000);
        let nanos = nanos.rem_euclid(1_000_000_000) as u32;
        Timestamp { secs, nanos }
    }

    /// A whole-second UTC instant from calendar fields; `None` for a day or time that does not
    /// exist (a leap second cannot be built this way, as with chrono's `with_ymd_and_hms`).
    pub const fn with_ymd_and_hms(
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        min: u32,
        sec: u32,
    ) -> Option<Timestamp> {
        match Date::from_ymd_opt(year, month, day) {
            Some(d) => d.and_hms_opt(hour, min, sec),
            None => None,
        }
    }

    /// Internal constructor for values already known to be valid.
    pub(crate) const fn from_parts(secs: i64, nanos: u32) -> Timestamp {
        Timestamp { secs, nanos }
    }

    /// Unix seconds (a leap second counts as the `:59` second it extends).
    pub const fn timestamp(&self) -> i64 {
        self.secs
    }
    pub const fn timestamp_millis(&self) -> i64 {
        self.secs * 1_000 + self.timestamp_subsec_millis() as i64
    }
    pub const fn timestamp_micros(&self) -> i64 {
        self.secs * 1_000_000 + self.timestamp_subsec_micros() as i64
    }
    /// Unix nanoseconds, or `None` outside 1677..2262.
    pub const fn timestamp_nanos_opt(&self) -> Option<i64> {
        let mut secs = self.secs;
        let mut subsec = self.nanos as i64;
        // The negative case is computed as `(secs + 1) * 1e9 + (ns - 1e9)`, so the temporary does
        // not underflow where the result still fits.
        if secs < 0 {
            subsec -= 1_000_000_000;
            secs += 1;
        }
        match secs.checked_mul(1_000_000_000) {
            Some(n) => n.checked_add(subsec),
            None => None,
        }
    }
    /// The nanosecond part, `1_000_000_000..2_000_000_000` inside a leap second.
    pub const fn timestamp_subsec_nanos(&self) -> u32 {
        self.nanos
    }
    pub const fn timestamp_subsec_millis(&self) -> u32 {
        self.nanos / 1_000_000
    }
    pub const fn timestamp_subsec_micros(&self) -> u32 {
        self.nanos / 1_000
    }

    /// The UTC calendar day this instant falls in.
    pub const fn date_naive(&self) -> Date {
        Date::from_day(self.secs.div_euclid(SECS_PER_DAY))
    }

    /// `(day number, seconds since midnight, nanosecond part)`.
    pub(crate) const fn split(&self) -> (i64, u32, u32) {
        (
            self.secs.div_euclid(SECS_PER_DAY),
            self.secs.rem_euclid(SECS_PER_DAY) as u32,
            self.nanos,
        )
    }
}

impl Default for Timestamp {
    /// The Unix epoch, as chrono's `DateTime<Utc>::default()`.
    fn default() -> Self {
        Timestamp::UNIX_EPOCH
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{Duration, SecondsFormat};

    /// Where chrono and jiff part ways, chrono's behaviour is the contract (D73).
    #[test]
    fn the_far_future_sentinel_and_a_leap_second_are_values_jiff_cannot_hold() {
        let forever =
            Timestamp::parse_from_rfc3339("9999-12-31T23:59:59Z").expect("chrono took it");
        assert_eq!(forever.to_storage(), "9999-12-31T23:59:59.000000000Z");
        assert!(
            forever.to_jiff().is_none(),
            "past jiff's 9999-12-30T22:00:00.999999999Z"
        );

        let leap = Timestamp::parse_from_rfc3339("2016-12-31T23:59:60.5Z").expect("chrono took it");
        assert_eq!(leap.to_storage(), "2016-12-31T23:59:60.500000000Z");
        assert_eq!(
            leap.timestamp(),
            1_483_228_799,
            "a leap second counts as :59"
        );
        let midnight = Timestamp::with_ymd_and_hms(2017, 1, 1, 0, 0, 0).unwrap();
        assert!(
            leap < midnight,
            "a leap second orders before the next midnight"
        );
        // ...but chrono's arithmetic counts it as overlapping the next second: midnight is half a
        // second before `23:59:60.5` and level with `23:59:60.0`. Odd, and kept.
        assert_eq!(midnight - leap, Duration::milliseconds(-500));
        let leap_start = Timestamp::parse_from_rfc3339("2016-12-31T23:59:60Z").unwrap();
        assert_eq!(midnight - leap_start, Duration::zero());
        assert!(leap.to_jiff().is_none());
    }

    #[test]
    fn max_utc_is_chrono_s_and_saturating_arithmetic_stops_there() {
        assert_eq!(
            Timestamp::MAX_UTC.to_rfc3339_opts(SecondsFormat::Nanos, true),
            "+262142-12-31T23:59:59.999999999Z"
        );
        assert_eq!(
            Timestamp::MAX_UTC.checked_add_signed(Duration::nanoseconds(1)),
            None
        );
        assert_eq!(
            Timestamp::MIN_UTC.checked_sub_signed(Duration::nanoseconds(1)),
            None
        );
    }

    #[test]
    fn now_comes_from_jiff_and_round_trips_through_it() {
        let t = Timestamp::now();
        assert_eq!(
            Timestamp::from(t.to_jiff().expect("today is in jiff's range")),
            t
        );
    }
}
