//! `Timestamp::format`: the strftime subset LightTrack renders with, written as chrono did.
//!
//! Supported: `%Y %m %d %H %M %S %b %%`, each numeric one with chrono's `-` (no padding), `_`
//! (space) and `0` (zero) modifiers. Any other specifier makes the `Display` fail, which is also
//! what chrono's `DelayedFormat` did for a specifier it could not render — and `to_string()` then
//! panics. Every format string in the workspace is a literal held to chrono's output by the golden
//! record, so a new one is added here and to the record together.

use std::fmt::{self, Write};

use super::civil;
use super::timestamp::Timestamp;

const SHORT_MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

#[derive(Clone, Copy)]
enum Pad {
    None,
    Zero,
    Space,
}

/// A timestamp waiting to be written in a strftime pattern; see [`Timestamp::format`].
pub struct Formatted<'a> {
    t: Timestamp,
    pattern: &'a str,
}

impl Timestamp {
    /// Render with a strftime pattern from the supported subset (see the module docs).
    pub fn format<'a>(&self, pattern: &'a str) -> Formatted<'a> {
        Formatted { t: *self, pattern }
    }
}

fn write_two(w: &mut impl Write, v: u32, pad: Pad) -> fmt::Result {
    match (v / 10, pad) {
        (0, Pad::None) => {}
        (0, Pad::Space) => w.write_char(' ')?,
        (tens, _) => w.write_char(char::from(b'0' + tens as u8))?,
    }
    w.write_char(char::from(b'0' + (v % 10) as u8))
}

/// chrono's `%Y`: four digits for 1000..=9999, otherwise padded to four with a sign outside
/// 0..=9999.
fn write_year(w: &mut impl Write, year: i32, pad: Pad) -> fmt::Result {
    if (1000..=9999).contains(&year) {
        return write!(w, "{year}");
    }
    let signed = !(0..10_000).contains(&year);
    match (signed, pad) {
        (true, Pad::None) => write!(w, "{year:+}"),
        (true, Pad::Zero) => write!(w, "{year:+05}"),
        (true, Pad::Space) => write!(w, "{year:+5}"),
        (false, Pad::None) => write!(w, "{year}"),
        (false, Pad::Zero) => write!(w, "{year:04}"),
        (false, Pad::Space) => write!(w, "{year:4}"),
    }
}

impl fmt::Display for Formatted<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (day, sod, frac) = self.t.split();
        let (year, month, mday) = civil::civil_from_days(day);
        let second = sod % 60 + frac / 1_000_000_000;
        let mut chars = self.pattern.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                f.write_char(c)?;
                continue;
            }
            let mut spec = chars.next().ok_or(fmt::Error)?;
            let mut pad = Pad::Zero;
            if let Some(p) = match spec {
                '-' => Some(Pad::None),
                '_' => Some(Pad::Space),
                '0' => Some(Pad::Zero),
                _ => None,
            } {
                pad = p;
                spec = chars.next().ok_or(fmt::Error)?;
            }
            match spec {
                'Y' => write_year(f, year as i32, pad)?,
                'm' => write_two(f, month, pad)?,
                'd' => write_two(f, mday, pad)?,
                'H' => write_two(f, sod / 3_600, pad)?,
                'M' => write_two(f, sod / 60 % 60, pad)?,
                'S' => write_two(f, second, pad)?,
                'b' => f.write_str(SHORT_MONTHS[month as usize - 1])?,
                '%' => f.write_char('%')?,
                _ => return Err(fmt::Error),
            }
        }
        Ok(())
    }
}
