//! [`Duration`]: a signed span of time with chrono `TimeDelta`'s range, rounding and rendering.
//!
//! Ported from chrono 0.4.45 (`time_delta.rs`, MIT OR Apache-2.0) so every bound, every
//! `num_*` truncation and the ISO 8601 `Display` stay what callers and stored strings saw.

use std::fmt;
use std::ops::Neg;

const NANOS_PER_SEC: i32 = 1_000_000_000;
const NANOS_PER_MILLI: i32 = 1_000_000;
const NANOS_PER_MICRO: i32 = 1_000;

/// A signed duration, `±(i64::MAX milliseconds)`, nanosecond precision.
///
/// Stored as whole seconds rounded down plus a non-negative nanosecond part, so the derived
/// ordering is the numeric one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Duration {
    secs: i64,
    nanos: i32,
}

/// A conversion between [`Duration`] and `std::time::Duration` that does not fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutOfRangeError;

impl fmt::Display for OutOfRangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Source duration value is out of range for the target type")
    }
}

impl std::error::Error for OutOfRangeError {}

const fn div_mod_floor(a: i64, b: i64) -> (i64, i64) {
    (a.div_euclid(b), a.rem_euclid(b))
}

impl Duration {
    /// The most negative duration: `-i64::MAX` milliseconds.
    pub const MIN: Duration = Duration {
        secs: -i64::MAX / 1_000 - 1,
        nanos: NANOS_PER_SEC + (-i64::MAX % 1_000) as i32 * NANOS_PER_MILLI,
    };
    /// The largest duration: `i64::MAX` milliseconds.
    pub const MAX: Duration = Duration {
        secs: i64::MAX / 1_000,
        nanos: (i64::MAX % 1_000) as i32 * NANOS_PER_MILLI,
    };

    /// `secs` seconds plus `nanos` (below one billion) nanoseconds, if inside the range.
    pub const fn new(secs: i64, nanos: u32) -> Option<Duration> {
        if secs < Self::MIN.secs
            || secs > Self::MAX.secs
            || nanos >= 1_000_000_000
            || (secs == Self::MAX.secs && nanos > Self::MAX.nanos as u32)
            || (secs == Self::MIN.secs && nanos < Self::MIN.nanos as u32)
        {
            return None;
        }
        Some(Duration {
            secs,
            nanos: nanos as i32,
        })
    }

    pub const fn zero() -> Duration {
        Duration { secs: 0, nanos: 0 }
    }
    pub const fn is_zero(&self) -> bool {
        self.secs == 0 && self.nanos == 0
    }

    pub const fn try_weeks(weeks: i64) -> Option<Duration> {
        match weeks.checked_mul(604_800) {
            Some(s) => Self::try_seconds(s),
            None => None,
        }
    }
    pub const fn try_days(days: i64) -> Option<Duration> {
        match days.checked_mul(86_400) {
            Some(s) => Self::try_seconds(s),
            None => None,
        }
    }
    pub const fn try_hours(hours: i64) -> Option<Duration> {
        match hours.checked_mul(3_600) {
            Some(s) => Self::try_seconds(s),
            None => None,
        }
    }
    pub const fn try_minutes(minutes: i64) -> Option<Duration> {
        match minutes.checked_mul(60) {
            Some(s) => Self::try_seconds(s),
            None => None,
        }
    }
    pub const fn try_seconds(seconds: i64) -> Option<Duration> {
        Self::new(seconds, 0)
    }
    pub const fn try_milliseconds(milliseconds: i64) -> Option<Duration> {
        if milliseconds < -i64::MAX {
            return None;
        }
        let (secs, millis) = div_mod_floor(milliseconds, 1_000);
        Some(Duration {
            secs,
            nanos: millis as i32 * NANOS_PER_MILLI,
        })
    }

    /// # Panics
    /// Outside the range, like every unit constructor below (use the `try_` form to check).
    #[track_caller]
    pub const fn weeks(weeks: i64) -> Duration {
        Self::try_weeks(weeks).expect("Duration::weeks out of bounds")
    }
    #[track_caller]
    pub const fn days(days: i64) -> Duration {
        Self::try_days(days).expect("Duration::days out of bounds")
    }
    #[track_caller]
    pub const fn hours(hours: i64) -> Duration {
        Self::try_hours(hours).expect("Duration::hours out of bounds")
    }
    #[track_caller]
    pub const fn minutes(minutes: i64) -> Duration {
        Self::try_minutes(minutes).expect("Duration::minutes out of bounds")
    }
    #[track_caller]
    pub const fn seconds(seconds: i64) -> Duration {
        Self::try_seconds(seconds).expect("Duration::seconds out of bounds")
    }
    #[track_caller]
    pub const fn milliseconds(milliseconds: i64) -> Duration {
        Self::try_milliseconds(milliseconds).expect("Duration::milliseconds out of bounds")
    }
    /// Never out of range: `i64` microseconds is a narrower span than the type holds.
    pub const fn microseconds(microseconds: i64) -> Duration {
        let (secs, micros) = div_mod_floor(microseconds, 1_000_000);
        Duration {
            secs,
            nanos: micros as i32 * NANOS_PER_MICRO,
        }
    }
    /// Never out of range.
    pub const fn nanoseconds(nanos: i64) -> Duration {
        let (secs, nanos) = div_mod_floor(nanos, NANOS_PER_SEC as i64);
        Duration {
            secs,
            nanos: nanos as i32,
        }
    }

    /// Whole seconds, truncated toward zero.
    pub const fn num_seconds(&self) -> i64 {
        if self.secs < 0 && self.nanos > 0 {
            self.secs + 1
        } else {
            self.secs
        }
    }
    /// The sub-second part, with the sign of the duration.
    pub const fn subsec_nanos(&self) -> i32 {
        if self.secs < 0 && self.nanos > 0 {
            self.nanos - NANOS_PER_SEC
        } else {
            self.nanos
        }
    }
    pub const fn num_weeks(&self) -> i64 {
        self.num_days() / 7
    }
    pub const fn num_days(&self) -> i64 {
        self.num_seconds() / 86_400
    }
    pub const fn num_hours(&self) -> i64 {
        self.num_seconds() / 3_600
    }
    pub const fn num_minutes(&self) -> i64 {
        self.num_seconds() / 60
    }
    /// Whole milliseconds, truncated toward zero. Always fits: the range is `±i64::MAX` ms.
    pub const fn num_milliseconds(&self) -> i64 {
        self.num_seconds() * 1_000 + (self.subsec_nanos() / NANOS_PER_MILLI) as i64
    }
    pub const fn num_microseconds(&self) -> Option<i64> {
        match self.num_seconds().checked_mul(1_000_000) {
            Some(s) => s.checked_add((self.subsec_nanos() / NANOS_PER_MICRO) as i64),
            None => None,
        }
    }
    pub const fn num_nanoseconds(&self) -> Option<i64> {
        match self.num_seconds().checked_mul(NANOS_PER_SEC as i64) {
            Some(s) => s.checked_add(self.subsec_nanos() as i64),
            None => None,
        }
    }
    pub fn as_seconds_f64(self) -> f64 {
        self.secs as f64 + self.nanos as f64 / NANOS_PER_SEC as f64
    }

    pub const fn checked_add(&self, rhs: &Duration) -> Option<Duration> {
        let mut secs = self.secs + rhs.secs;
        let mut nanos = self.nanos + rhs.nanos;
        if nanos >= NANOS_PER_SEC {
            nanos -= NANOS_PER_SEC;
            secs += 1;
        }
        Self::new(secs, nanos as u32)
    }
    pub const fn checked_sub(&self, rhs: &Duration) -> Option<Duration> {
        let mut secs = self.secs - rhs.secs;
        let mut nanos = self.nanos - rhs.nanos;
        if nanos < 0 {
            nanos += NANOS_PER_SEC;
            secs -= 1;
        }
        Self::new(secs, nanos as u32)
    }
    /// chrono's `checked_mul`: checked against `i64` seconds, not against the duration range.
    pub const fn checked_mul(&self, rhs: i32) -> Option<Duration> {
        let total_nanos = self.nanos as i64 * rhs as i64;
        let (extra_secs, nanos) = div_mod_floor(total_nanos, NANOS_PER_SEC as i64);
        let secs: i128 = self.secs as i128 * rhs as i128 + extra_secs as i128;
        if secs <= i64::MIN as i128 || secs >= i64::MAX as i128 {
            return None;
        }
        Some(Duration {
            secs: secs as i64,
            nanos: nanos as i32,
        })
    }
    pub const fn checked_div(&self, rhs: i32) -> Option<Duration> {
        if rhs == 0 {
            return None;
        }
        let secs = self.secs / rhs as i64;
        let carry = self.secs % rhs as i64;
        let extra_nanos = carry * NANOS_PER_SEC as i64 / rhs as i64;
        let nanos = self.nanos / rhs + extra_nanos as i32;
        let (secs, nanos) = match nanos {
            i32::MIN..=-1 => (secs - 1, nanos + NANOS_PER_SEC),
            NANOS_PER_SEC..=i32::MAX => (secs + 1, nanos - NANOS_PER_SEC),
            _ => (secs, nanos),
        };
        Some(Duration { secs, nanos })
    }
    pub const fn abs(&self) -> Duration {
        if self.secs < 0 && self.nanos != 0 {
            Duration {
                secs: (self.secs + 1).abs(),
                nanos: NANOS_PER_SEC - self.nanos,
            }
        } else {
            Duration {
                secs: self.secs.abs(),
                nanos: self.nanos,
            }
        }
    }

    pub const fn from_std(d: std::time::Duration) -> Result<Duration, OutOfRangeError> {
        if d.as_secs() > Self::MAX.secs as u64 {
            return Err(OutOfRangeError);
        }
        match Self::new(d.as_secs() as i64, d.subsec_nanos()) {
            Some(d) => Ok(d),
            None => Err(OutOfRangeError),
        }
    }
    pub const fn to_std(&self) -> Result<std::time::Duration, OutOfRangeError> {
        if self.secs < 0 {
            return Err(OutOfRangeError);
        }
        Ok(std::time::Duration::new(
            self.secs as u64,
            self.nanos as u32,
        ))
    }
}

impl Neg for Duration {
    type Output = Duration;
    fn neg(self) -> Duration {
        let (secs_diff, nanos) = match self.nanos {
            0 => (0, 0),
            nanos => (1, NANOS_PER_SEC - nanos),
        };
        Duration {
            secs: -self.secs - secs_diff,
            nanos,
        }
    }
}
