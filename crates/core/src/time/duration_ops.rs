//! [`Duration`]'s operators and its ISO 8601 `Display`, as chrono's `TimeDelta` had them: the
//! operators panic where the `checked_` forms return `None`.

use std::fmt;
use std::ops::{Add, AddAssign, Div, Mul, Sub, SubAssign};

use super::duration::Duration;

impl Add for Duration {
    type Output = Duration;
    #[track_caller]
    fn add(self, rhs: Duration) -> Duration {
        self.checked_add(&rhs)
            .expect("`Duration + Duration` overflowed")
    }
}

impl Sub for Duration {
    type Output = Duration;
    #[track_caller]
    fn sub(self, rhs: Duration) -> Duration {
        self.checked_sub(&rhs)
            .expect("`Duration - Duration` overflowed")
    }
}

impl AddAssign for Duration {
    #[track_caller]
    fn add_assign(&mut self, rhs: Duration) {
        *self = *self + rhs;
    }
}

impl SubAssign for Duration {
    #[track_caller]
    fn sub_assign(&mut self, rhs: Duration) {
        *self = *self - rhs;
    }
}

impl Mul<i32> for Duration {
    type Output = Duration;
    #[track_caller]
    fn mul(self, rhs: i32) -> Duration {
        self.checked_mul(rhs).expect("`Duration * i32` overflowed")
    }
}

impl Div<i32> for Duration {
    type Output = Duration;
    #[track_caller]
    fn div(self, rhs: i32) -> Duration {
        self.checked_div(rhs).expect("`i32` is zero")
    }
}

impl std::iter::Sum for Duration {
    fn sum<I: Iterator<Item = Duration>>(iter: I) -> Duration {
        iter.fold(Duration::zero(), |a, b| a + b)
    }
}

impl<'a> std::iter::Sum<&'a Duration> for Duration {
    fn sum<I: Iterator<Item = &'a Duration>>(iter: I) -> Duration {
        iter.fold(Duration::zero(), |a, b| a + *b)
    }
}

/// ISO 8601, as chrono printed it: `PT3600S`, `-PT0.5S`, `P0D`.
impl fmt::Display for Duration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (abs, sign) = if *self < Duration::zero() {
            (-*self, "-")
        } else {
            (*self, "")
        };
        write!(f, "{sign}P")?;
        if abs.is_zero() {
            return f.write_str("0D");
        }
        // Non-negative, so whole seconds and the sub-second part are the stored fields.
        write!(f, "T{}", abs.num_seconds())?;
        if abs.subsec_nanos() > 0 {
            let mut figures = 9usize;
            let mut digits = abs.subsec_nanos();
            while digits % 10 == 0 {
                digits /= 10;
                figures -= 1;
            }
            write!(f, ".{digits:0figures$}")?;
        }
        f.write_str("S")
    }
}
