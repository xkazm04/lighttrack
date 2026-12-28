//! Rendering a [`Timestamp`]: RFC 3339 in each precision, `Display` and `Debug`, all byte for byte
//! what chrono 0.4.45 wrote (`format/formatting.rs`, MIT OR Apache-2.0).

use std::fmt::{self, Write};

use super::civil;
use super::timestamp::Timestamp;

/// How many fractional-second digits an RFC 3339 rendering carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SecondsFormat {
    /// None.
    Secs,
    /// Exactly 3.
    Millis,
    /// Exactly 6.
    Micros,
    /// Exactly 9: the fixed-width storage form.
    Nanos,
    /// 0, 3, 6 or 9 — the fewest that show the value. The JSON wire form.
    AutoSi,
}

/// A year as RFC 3339 and `Display` write it: four digits for 0..=9999, otherwise a sign and at
/// least four digits.
pub(crate) fn write_year(w: &mut impl Write, year: i32) -> fmt::Result {
    if (0..=9999).contains(&year) {
        write!(w, "{year:04}")
    } else {
        write!(w, "{year:+05}")
    }
}

/// The time of day with a leap second shown as `:60`, and the remaining nanoseconds.
fn hms(sod: u32, frac: u32) -> (u32, u32, u32, u32) {
    let (h, m, mut s) = (sod / 3_600, sod / 60 % 60, sod % 60);
    let mut nano = frac;
    if nano >= 1_000_000_000 {
        s += 1;
        nano -= 1_000_000_000;
    }
    (h, m, s, nano)
}

fn write_auto_fraction(w: &mut impl Write, nano: u32) -> fmt::Result {
    if nano == 0 {
        Ok(())
    } else if nano.is_multiple_of(1_000_000) {
        write!(w, ".{:03}", nano / 1_000_000)
    } else if nano.is_multiple_of(1_000) {
        write!(w, ".{:06}", nano / 1_000)
    } else {
        write!(w, ".{nano:09}")
    }
}

fn write_date(w: &mut impl Write, day: i64) -> fmt::Result {
    let (y, m, d) = civil::civil_from_days(day);
    write_year(w, y as i32)?;
    write!(w, "-{m:02}-{d:02}")
}

pub(crate) fn write_rfc3339(
    w: &mut impl Write,
    t: &Timestamp,
    secform: SecondsFormat,
    use_z: bool,
) -> fmt::Result {
    let (day, sod, frac) = t.split();
    write_date(w, day)?;
    let (h, m, s, nano) = hms(sod, frac);
    write!(w, "T{h:02}:{m:02}:{s:02}")?;
    match secform {
        SecondsFormat::Secs => {}
        SecondsFormat::Millis => write!(w, ".{:03}", nano / 1_000_000)?,
        SecondsFormat::Micros => write!(w, ".{:06}", nano / 1_000)?,
        SecondsFormat::Nanos => write!(w, ".{nano:09}")?,
        SecondsFormat::AutoSi => write_auto_fraction(w, nano)?,
    }
    w.write_str(if use_z { "Z" } else { "+00:00" })
}

/// `YYYY-MM-DDTHH:MM:SS[.fff]` without the offset: chrono's `NaiveDateTime` debug form.
fn write_naive(w: &mut impl Write, t: &Timestamp, sep: char) -> fmt::Result {
    let (day, sod, frac) = t.split();
    write_date(w, day)?;
    let (h, m, s, nano) = hms(sod, frac);
    write!(w, "{sep}{h:02}:{m:02}:{s:02}")?;
    write_auto_fraction(w, nano)
}

impl Timestamp {
    /// RFC 3339 with the given precision; `use_z` writes `Z`, otherwise `+00:00`.
    ///
    /// Anything compared against a stored column must be `(SecondsFormat::Nanos, true)` —
    /// [`Timestamp::to_storage`] — so string order is time order (`ts_format_guard` holds callers to
    /// it).
    pub fn to_rfc3339_opts(&self, secform: SecondsFormat, use_z: bool) -> String {
        let mut s = String::with_capacity(38);
        write_rfc3339(&mut s, self, secform, use_z).expect("writing to a String cannot fail");
        s
    }

    /// RFC 3339 as chrono's `to_rfc3339` wrote it: the fewest fractional digits and `+00:00`.
    /// For people and for wire bodies that are parsed back, never for a stored-column comparison.
    pub fn to_rfc3339(&self) -> String {
        self.to_rfc3339_opts(SecondsFormat::AutoSi, false)
    }

    /// The storage form: fixed-width UTC RFC 3339 with exactly nine fractional digits and `Z`
    /// (`2026-05-31T00:07:14.110948400Z`). Fixed width makes string order time order for every
    /// year 0..=9999, which is what SQLite, Postgres and Firestore compare.
    pub fn to_storage(&self) -> String {
        self.to_rfc3339_opts(SecondsFormat::Nanos, true)
    }
}

/// `2026-05-31 00:07:14.110948400 UTC`, as chrono displayed a `DateTime<Utc>`.
impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_naive(f, self, ' ')?;
        f.write_str(" UTC")
    }
}

/// `2026-05-31T00:07:14.110948400Z`, as chrono debug-printed a `DateTime<Utc>`.
impl fmt::Debug for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_naive(f, self, 'T')?;
        f.write_char('Z')
    }
}

#[cfg(test)]
mod tests {
    use crate::time::Timestamp;

    #[test]
    fn storage_is_fixed_width_and_the_wire_form_is_shortest() {
        let t = Timestamp::from_timestamp(1_780_186_034, 110_948_400).unwrap();
        assert_eq!(t.to_storage(), "2026-05-31T00:07:14.110948400Z");
        assert_eq!(
            serde_json::to_string(&t).unwrap(),
            "\"2026-05-31T00:07:14.110948400Z\""
        );
        let whole = Timestamp::from_timestamp(1_780_186_034, 0).unwrap();
        assert_eq!(whole.to_storage(), "2026-05-31T00:07:14.000000000Z");
        assert_eq!(
            serde_json::to_string(&whole).unwrap(),
            "\"2026-05-31T00:07:14Z\""
        );
        assert_eq!(whole.to_rfc3339(), "2026-05-31T00:07:14+00:00");
    }
}
