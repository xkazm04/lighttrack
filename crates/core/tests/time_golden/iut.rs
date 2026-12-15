//! The implementation under test, behind the narrow surface the golden checks use. The checks in
//! `main.rs` never name a time library: this file wrapped chrono when the record was written, and
//! wraps `lighttrack_core::time` now, with every assertion unchanged.

use lighttrack_core::time::{Date, Duration, SecondsFormat, Timestamp};

pub type T = Timestamp;
pub type D = Duration;

pub fn from_parts(secs: i64, nanos: u32) -> Option<T> {
    Timestamp::from_timestamp(secs, nanos)
}
pub fn parts(t: T) -> (i64, u32) {
    (t.timestamp(), t.timestamp_subsec_nanos())
}
pub fn d_from(s: i64, ns: i32) -> D {
    Duration::seconds(s) + Duration::nanoseconds(ns as i64)
}
pub fn d_parts(d: D) -> (i64, i32) {
    (d.num_seconds(), d.subsec_nanos())
}

pub fn storage(t: T) -> String {
    t.to_storage()
}
pub fn json(t: T) -> String {
    serde_json::to_string(&t).expect("serialize")
}
pub fn rfc3339(t: T) -> String {
    t.to_rfc3339()
}
pub fn rfc3339_opts(t: T, label: &str, z: bool) -> String {
    let f = match label {
        "Secs" => SecondsFormat::Secs,
        "Millis" => SecondsFormat::Millis,
        "Micros" => SecondsFormat::Micros,
        "Nanos" => SecondsFormat::Nanos,
        "AutoSi" => SecondsFormat::AutoSi,
        other => panic!("unknown seconds format {other}"),
    };
    t.to_rfc3339_opts(f, z)
}
pub fn display(t: T) -> String {
    t.to_string()
}
pub fn debug(t: T) -> String {
    format!("{t:?}")
}
pub fn millis(t: T) -> i64 {
    t.timestamp_millis()
}
pub fn micros(t: T) -> i64 {
    t.timestamp_micros()
}
pub fn nanos_total(t: T) -> Option<i64> {
    t.timestamp_nanos_opt()
}
pub fn date(t: T) -> String {
    t.date_naive().to_string()
}
/// chrono's `date.format("%Y-%m-%d")`; `Date`'s `Display` is that format.
pub fn date_format(t: T) -> String {
    format!("{}", t.date_naive())
}
pub fn start_of_day(t: T) -> Option<T> {
    Some(t.date_naive().start_of_day())
}
pub fn format(t: T, f: &str) -> String {
    t.format(f).to_string()
}

pub fn parse_rfc3339(s: &str) -> Result<T, String> {
    Timestamp::parse_from_rfc3339(s).map_err(|e| e.to_string())
}
pub fn from_str(s: &str) -> Result<T, String> {
    s.parse::<T>().map_err(|e| e.to_string())
}
pub fn serde_from(doc: &str) -> Result<T, String> {
    serde_json::from_str::<T>(doc).map_err(|e| e.to_string())
}
pub fn serde_opt_from(doc: &str) -> Result<Option<T>, String> {
    serde_json::from_str::<Option<T>>(doc).map_err(|e| e.to_string())
}
pub fn parse_date(s: &str) -> Result<String, String> {
    Date::parse_ymd(s)
        .map(|d| d.to_string())
        .map_err(|e| e.to_string())
}

pub fn ctor(unit: &str, v: i64) -> Option<D> {
    match unit {
        "days" => Duration::try_days(v),
        "hours" => Duration::try_hours(v),
        "minutes" => Duration::try_minutes(v),
        "seconds" => Duration::try_seconds(v),
        "milliseconds" => Duration::try_milliseconds(v),
        "microseconds" => Some(Duration::microseconds(v)),
        "nanoseconds" => Some(Duration::nanoseconds(v)),
        other => panic!("unknown unit {other}"),
    }
}
/// `(days, hours, minutes, seconds, milliseconds)` — the whole-unit views.
pub fn d_nums(d: D) -> [i64; 5] {
    [
        d.num_days(),
        d.num_hours(),
        d.num_minutes(),
        d.num_seconds(),
        d.num_milliseconds(),
    ]
}
pub fn d_micros_nanos(d: D) -> (Option<i64>, Option<i64>) {
    (d.num_microseconds(), d.num_nanoseconds())
}
pub fn d_display(d: D) -> String {
    d.to_string()
}
pub fn d_abs(d: D) -> D {
    d.abs()
}
pub fn d_neg(d: D) -> D {
    -d
}
pub fn d_to_std(d: D) -> Option<std::time::Duration> {
    d.to_std().ok()
}
pub fn d_is_zero(d: D) -> bool {
    d.is_zero()
}
pub fn d_from_std(s: std::time::Duration) -> Option<D> {
    Duration::from_std(s).ok()
}
pub fn d_add(a: D, b: D) -> Option<D> {
    a.checked_add(&b)
}
pub fn d_sub(a: D, b: D) -> Option<D> {
    a.checked_sub(&b)
}

pub fn add(t: T, d: D) -> Option<T> {
    t.checked_add_signed(d)
}
pub fn sub(t: T, d: D) -> Option<T> {
    t.checked_sub_signed(d)
}
/// The panicking operator form, which production code mostly uses.
pub fn add_op(t: T, d: D) -> T {
    t + d
}
pub fn since(a: T, b: T) -> D {
    a.signed_duration_since(b)
}
pub fn sub_op(a: T, b: T) -> D {
    a - b
}
pub fn date_add(t: T, d: D) -> Option<String> {
    t.date_naive().checked_add_signed(d).map(|x| x.to_string())
}

pub fn from_millis(ms: i64) -> Option<T> {
    Timestamp::from_timestamp_millis(ms)
}
pub fn from_nanos(ns: i64) -> T {
    Timestamp::from_timestamp_nanos(ns)
}
pub fn ymd_hms(y: i32, m: u32, d: u32, h: u32, mi: u32, s: u32) -> Option<T> {
    Timestamp::with_ymd_and_hms(y, m, d, h, mi, s)
}
pub fn date_ymd(y: i32, m: u32, d: u32) -> Option<String> {
    Date::from_ymd_opt(y, m, d).map(|x| x.to_string())
}
pub fn and_hms(y: i32, m: u32, d: u32, h: u32, mi: u32, s: u32) -> Option<T> {
    Date::from_ymd_opt(y, m, d).and_then(|x| x.and_hms_opt(h, mi, s))
}
pub fn min_utc() -> T {
    Timestamp::MIN_UTC
}
pub fn max_utc() -> T {
    Timestamp::MAX_UTC
}
pub fn unix_epoch() -> T {
    Timestamp::UNIX_EPOCH
}
pub fn default() -> T {
    T::default()
}
