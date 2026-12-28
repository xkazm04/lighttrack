//! The JSON wire and schema forms of [`Timestamp`], and its jiff conversions.
//!
//! Serialize: RFC 3339 with 0, 3, 6 or 9 fractional digits and `Z` — chrono's serde output.
//! Deserialize: a string, parsed by `FromStr` (chrono's relaxed RFC 3339), failing with chrono's
//! message; a non-string fails with chrono's "expected" text. Schema: `string` / `date-time`,
//! inlined, as schemars' `chrono04` feature emitted for `DateTime<Utc>`.

use std::borrow::Cow;
use std::fmt;

use schemars::{json_schema, JsonSchema, Schema, SchemaGenerator};
use serde::{de, Deserialize, Deserializer, Serialize, Serializer};

use super::duration::{Duration, OutOfRangeError};
use super::fmt::{write_rfc3339, SecondsFormat};
use super::timestamp::Timestamp;

struct Wire<'a>(&'a Timestamp);

impl fmt::Display for Wire<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_rfc3339(f, self.0, SecondsFormat::AutoSi, true)
    }
}

impl Serialize for Timestamp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&Wire(self))
    }
}

struct Visitor;

impl de::Visitor<'_> for Visitor {
    type Value = Timestamp;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an RFC 3339 formatted date and time string")
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Timestamp, E> {
        value.parse().map_err(E::custom)
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Timestamp, D::Error> {
        deserializer.deserialize_str(Visitor)
    }
}

impl JsonSchema for Timestamp {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "DateTime".into()
    }

    fn schema_id() -> Cow<'static, str> {
        "lighttrack_core::time::Timestamp".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "format": "date-time"
        })
    }
}

/// Every jiff instant is in range (jiff's span is narrower), so this cannot fail.
impl From<jiff::Timestamp> for Timestamp {
    fn from(t: jiff::Timestamp) -> Timestamp {
        let (mut secs, mut nanos) = (t.as_second(), t.subsec_nanosecond());
        if nanos < 0 {
            secs -= 1;
            nanos += 1_000_000_000;
        }
        Timestamp::from_timestamp(secs, nanos as u32)
            .expect("jiff's range lies inside LightTrack's")
    }
}

impl Timestamp {
    /// The same instant as a `jiff::Timestamp`, or `None` for a leap second or an instant past
    /// jiff's range (years beyond ±9999, or after 9999-12-30T22:00:00.999999999Z).
    pub fn to_jiff(&self) -> Option<jiff::Timestamp> {
        let nanos = i32::try_from(self.timestamp_subsec_nanos()).ok()?;
        if nanos >= 1_000_000_000 {
            return None;
        }
        jiff::Timestamp::new(self.timestamp(), nanos).ok()
    }
}

impl TryFrom<jiff::SignedDuration> for Duration {
    type Error = OutOfRangeError;
    /// jiff's signed duration spans `i64` seconds; this type spans `i64` milliseconds.
    fn try_from(d: jiff::SignedDuration) -> Result<Duration, OutOfRangeError> {
        Duration::try_seconds(d.as_secs())
            .and_then(|s| s.checked_add(&Duration::nanoseconds(i64::from(d.subsec_nanos()))))
            .ok_or(OutOfRangeError)
    }
}

impl From<Duration> for jiff::SignedDuration {
    /// Always fits: jiff's signed duration spans `i64` seconds.
    fn from(d: Duration) -> jiff::SignedDuration {
        jiff::SignedDuration::new(d.num_seconds(), d.subsec_nanos())
    }
}

#[cfg(test)]
mod tests {
    use crate::time::Timestamp;

    #[test]
    fn the_schema_is_the_one_chrono04_emitted() {
        let schema = schemars::schema_for!(Option<Timestamp>);
        let v = serde_json::to_value(&schema).unwrap();
        assert_eq!(v["type"], serde_json::json!(["string", "null"]));
        assert_eq!(v["format"], "date-time");
    }

    #[test]
    fn deserializing_takes_what_chrono_s_from_str_took() {
        let t: Timestamp = serde_json::from_str("\"2026-05-31 00:07:14 UTC\"").unwrap();
        assert_eq!(t.to_storage(), "2026-05-31T00:07:14.000000000Z");
        let err = serde_json::from_str::<Timestamp>("\"2026-05-31\"").unwrap_err();
        assert_eq!(
            err.to_string(),
            "premature end of input at line 1 column 12"
        );
    }
}
