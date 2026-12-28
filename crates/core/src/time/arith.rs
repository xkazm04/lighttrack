//! Instant arithmetic, leap seconds included, ported from chrono 0.4.45's `NaiveTime` /
//! `NaiveDateTime` (MIT OR Apache-2.0). A leap second behaves as it did there: adding or
//! subtracting a whole second leaves it, a sub-second step can stay inside it, and the distance
//! from `23:59:60` to the next midnight is zero.

use std::ops::{Add, AddAssign, Sub, SubAssign};

use super::civil::{self, SECS_PER_DAY};
use super::duration::Duration;
use super::timestamp::Timestamp;

const NANOS: i32 = 1_000_000_000;

/// `NaiveTime::overflowing_add_signed`: the new time of day, and whole seconds carried into the
/// day (always a multiple of a day).
fn overflowing_add(sod: u32, frac: u32, rhs: Duration) -> (u32, u32, i64) {
    let mut secs = sod as i64;
    let mut frac = frac as i32;
    let secs_to_add = rhs.num_seconds();
    let frac_to_add = rhs.subsec_nanos();

    if frac >= NANOS {
        if secs_to_add > 0 || (frac_to_add > 0 && frac >= 2 * NANOS - frac_to_add) {
            frac -= NANOS;
        } else if secs_to_add < 0 {
            frac -= NANOS;
            secs += 1;
        } else {
            return (sod, (frac + frac_to_add) as u32, 0);
        }
    }

    let mut secs = secs + secs_to_add;
    frac += frac_to_add;
    if frac < 0 {
        frac += NANOS;
        secs -= 1;
    } else if frac >= NANOS {
        frac -= NANOS;
        secs += 1;
    }
    let in_day = secs.rem_euclid(SECS_PER_DAY);
    (in_day as u32, frac as u32, secs - in_day)
}

/// `NaiveTime::signed_duration_since`, as `(seconds, nanoseconds in 0..1e9)`.
fn time_since(a: (u32, u32), b: (u32, u32)) -> (i64, i64) {
    let mut secs = a.0 as i64 - b.0 as i64;
    let frac = a.1 as i64 - b.1 as i64;
    if a.0 > b.0 && b.1 >= NANOS as u32 {
        secs += 1;
    } else if a.0 < b.0 && a.1 >= NANOS as u32 {
        secs -= 1;
    }
    (
        secs + frac.div_euclid(NANOS as i64),
        frac.rem_euclid(NANOS as i64),
    )
}

impl Timestamp {
    /// `self + rhs`, or `None` past either end of the range.
    pub fn checked_add_signed(self, rhs: Duration) -> Option<Timestamp> {
        let (day, sod, frac) = self.split();
        let (sod, frac, carry) = overflowing_add(sod, frac, rhs);
        let day = day.checked_add(carry / SECS_PER_DAY)?;
        civil::day_in_range(day)
            .then(|| Timestamp::from_parts(day * SECS_PER_DAY + sod as i64, frac))
    }

    /// `self - rhs`, or `None` past either end of the range.
    pub fn checked_sub_signed(self, rhs: Duration) -> Option<Timestamp> {
        self.checked_add_signed(-rhs)
    }

    /// `self - rhs` as a duration. Never overflows: the widest span fits.
    pub fn signed_duration_since(self, rhs: Timestamp) -> Duration {
        let (d1, s1, f1) = self.split();
        let (d2, s2, f2) = rhs.split();
        let (secs, nanos) = time_since((s1, f1), (s2, f2));
        let total = (d1 - d2) * SECS_PER_DAY + secs;
        Duration::new(total, nanos as u32).expect("every span between two instants fits")
    }
}

impl Add<Duration> for Timestamp {
    type Output = Timestamp;
    /// # Panics
    /// Past either end of the range; use [`Timestamp::checked_add_signed`] where that can happen.
    #[track_caller]
    fn add(self, rhs: Duration) -> Timestamp {
        self.checked_add_signed(rhs)
            .expect("`Timestamp + Duration` overflowed")
    }
}

impl Sub<Duration> for Timestamp {
    type Output = Timestamp;
    #[track_caller]
    fn sub(self, rhs: Duration) -> Timestamp {
        self.checked_sub_signed(rhs)
            .expect("`Timestamp - Duration` overflowed")
    }
}

impl AddAssign<Duration> for Timestamp {
    #[track_caller]
    fn add_assign(&mut self, rhs: Duration) {
        *self = *self + rhs;
    }
}

impl SubAssign<Duration> for Timestamp {
    #[track_caller]
    fn sub_assign(&mut self, rhs: Duration) {
        *self = *self - rhs;
    }
}

impl Sub<Timestamp> for Timestamp {
    type Output = Duration;
    fn sub(self, rhs: Timestamp) -> Duration {
        self.signed_duration_since(rhs)
    }
}
