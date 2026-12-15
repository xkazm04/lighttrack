//! Run chrono over the corpus and write down everything it says. One function per golden file;
//! each returns the JSON document the file holds.

use chrono::{DateTime, NaiveDate, SecondsFormat, TimeDelta, TimeZone, Utc};
use serde_json::{json, Value};

use crate::corpus::{self, FORMATS};
use crate::corpus_numbers;
use crate::corpus_text;

pub const SECONDS_FORMATS: [(&str, SecondsFormat); 5] = [
    ("Secs", SecondsFormat::Secs),
    ("Millis", SecondsFormat::Millis),
    ("Micros", SecondsFormat::Micros),
    ("Nanos", SecondsFormat::Nanos),
    ("AutoSi", SecondsFormat::AutoSi),
];

pub fn instant(t: DateTime<Utc>) -> Value {
    json!({ "secs": t.timestamp(), "nanos": t.timestamp_subsec_nanos() })
}

pub fn opt_instant(t: Option<DateTime<Utc>>) -> Value {
    t.map_or(Value::Null, instant)
}

pub fn delta(d: TimeDelta) -> Value {
    json!({ "s": d.num_seconds(), "ns": d.subsec_nanos() })
}

fn verdict<T, E: std::fmt::Display>(r: Result<T, E>, ok: impl FnOnce(T) -> Value) -> Value {
    match r {
        Ok(v) => json!({ "ok": ok(v) }),
        Err(e) => json!({ "err": e.to_string() }),
    }
}

/// `instants.json`: every rendering and every integer view of each instant.
pub fn instants() -> Value {
    let rows: Vec<Value> = corpus::instants()
        .into_iter()
        .map(|(name, t)| {
            let mut opts = serde_json::Map::new();
            for (label, f) in SECONDS_FORMATS {
                for z in [false, true] {
                    opts.insert(format!("{label}/{z}"), json!(t.to_rfc3339_opts(f, z)));
                }
            }
            let formats: serde_json::Map<String, Value> = FORMATS
                .iter()
                .map(|f| (f.to_string(), json!(t.format(f).to_string())))
                .collect();
            let day = t.date_naive();
            let storage = t.to_rfc3339_opts(SecondsFormat::Nanos, true);
            let wire = serde_json::to_string(&t).expect("serialize");
            // Read each rendering back the way the code does, and render it again: the round trip
            // is not total (the strict parser refuses the signed years `fmt_ts` writes past 9999).
            let restore = |t: DateTime<Utc>| t.to_rfc3339_opts(SecondsFormat::Nanos, true);
            let round_trip = json!({
                "storage_rfc3339": verdict(DateTime::parse_from_rfc3339(&storage), |t| json!(restore(t.with_timezone(&Utc)))),
                "storage_from_str": verdict(storage.parse::<DateTime<Utc>>(), |t| json!(restore(t))),
                "json_serde": verdict(serde_json::from_str::<DateTime<Utc>>(&wire), |t| json!(serde_json::to_string(&t).expect("serialize"))),
            });
            json!({
                "name": name,
                "secs": t.timestamp(),
                "nanos": t.timestamp_subsec_nanos(),
                "storage": storage,
                "json": wire,
                "round_trip": round_trip,
                "rfc3339": t.to_rfc3339(),
                "opts": opts,
                "display": t.to_string(),
                "debug": format!("{t:?}"),
                "timestamp": t.timestamp(),
                "millis": t.timestamp_millis(),
                "micros": t.timestamp_micros(),
                "nanos_total": t.timestamp_nanos_opt(),
                "subsec_nanos": t.timestamp_subsec_nanos(),
                "date": day.to_string(),
                "date_format": day.format("%Y-%m-%d").to_string(),
                "start_of_day": opt_instant(day.and_hms_opt(0, 0, 0).map(|n| n.and_utc())),
                "formats": formats,
            })
        })
        .collect();
    Value::Array(rows)
}

/// `parse.json`: the strict, relaxed (FromStr / serde) and date parsers' verdict on each string.
pub fn parse() -> Value {
    let rows: Vec<Value> = corpus_text::parse_inputs()
        .into_iter()
        .map(|s| {
            let doc = serde_json::to_string(&s).expect("string");
            json!({
                "input": s,
                "rfc3339": verdict(DateTime::parse_from_rfc3339(&s), |t| instant(t.with_timezone(&Utc))),
                "from_str": verdict(s.parse::<DateTime<Utc>>(), instant),
                "serde": verdict(serde_json::from_str::<DateTime<Utc>>(&doc), instant),
                "date": verdict(NaiveDate::parse_from_str(&s, "%Y-%m-%d"), |d| json!(d.to_string())),
            })
        })
        .collect();
    Value::Array(rows)
}

/// `serde.json`: JSON documents that are not strings, and how deserializing one fails.
pub fn serde_docs() -> Value {
    let rows: Vec<Value> = corpus_text::SERDE_NON_STRINGS
        .iter()
        .map(|doc| {
            json!({
                "doc": doc,
                "result": verdict(serde_json::from_str::<DateTime<Utc>>(doc), instant),
                "option": verdict(serde_json::from_str::<Option<DateTime<Utc>>>(doc), opt_instant),
            })
        })
        .collect();
    Value::Array(rows)
}

fn try_ctor(unit: &str, v: i64) -> Option<TimeDelta> {
    match unit {
        "days" => TimeDelta::try_days(v),
        "hours" => TimeDelta::try_hours(v),
        "minutes" => TimeDelta::try_minutes(v),
        "seconds" => TimeDelta::try_seconds(v),
        "milliseconds" => TimeDelta::try_milliseconds(v),
        "microseconds" => Some(TimeDelta::microseconds(v)),
        "nanoseconds" => Some(TimeDelta::nanoseconds(v)),
        other => panic!("unknown unit {other}"),
    }
}

fn delta_views(d: TimeDelta) -> Value {
    json!({
        "s": d.num_seconds(),
        "ns": d.subsec_nanos(),
        "num_days": d.num_days(),
        "num_hours": d.num_hours(),
        "num_minutes": d.num_minutes(),
        "num_seconds": d.num_seconds(),
        "num_milliseconds": d.num_milliseconds(),
        "num_microseconds": d.num_microseconds(),
        "num_nanoseconds": d.num_nanoseconds(),
        "display": d.to_string(),
        "abs": delta(d.abs()),
        "neg": delta(-d),
        "to_std": d.to_std().ok().map(|s| json!({ "secs": s.as_secs(), "nanos": s.subsec_nanos() })),
        "is_zero": d.is_zero(),
    })
}

/// `durations.json`: constructors at their bounds, every integer view, std conversion, sums.
pub fn durations() -> Value {
    let ctors: Vec<Value> = corpus_numbers::duration_ctors()
        .into_iter()
        .map(
            |(unit, v)| json!({ "unit": unit, "value": v, "result": try_ctor(unit, v).map(delta) }),
        )
        .collect();
    let operands = corpus_numbers::operand_durations();
    let mut values: Vec<TimeDelta> = operands.clone();
    values.extend(
        corpus_numbers::duration_ctors()
            .into_iter()
            .filter_map(|(u, v)| try_ctor(u, v)),
    );
    let values: Vec<Value> = values.into_iter().map(delta_views).collect();
    let from_std: Vec<Value> = [
        (0u64, 0u32),
        (1, 500_000_000),
        (9_223_372_036_854_775, 807_000_000),
        (9_223_372_036_854_775, 807_000_001),
        (9_223_372_036_854_776, 0),
        (u64::MAX, 999_999_999),
    ]
    .into_iter()
    .map(|(s, n)| {
        let r = TimeDelta::from_std(std::time::Duration::new(s, n)).ok();
        json!({ "secs": s, "nanos": n, "result": r.map(delta) })
    })
    .collect();
    let mut sums = Vec::new();
    for a in &operands {
        for b in &operands {
            sums.push(json!({
                "a": delta(*a),
                "b": delta(*b),
                "add": a.checked_add(b).map(delta),
                "sub": a.checked_sub(b).map(delta),
            }));
        }
    }
    json!({ "ctors": ctors, "values": values, "from_std": from_std, "sums": sums })
}

/// `arith.json`: instant ± duration, instant − instant, ordering, and date + duration.
pub fn arith() -> Value {
    let named_and_seeded = corpus::instants();
    // The hand-named edges come first; the seeded spread is everything named `rand_*`.
    let named_count = named_and_seeded
        .iter()
        .take_while(|(n, _)| !n.starts_with("rand_"))
        .count();
    let instants: Vec<DateTime<Utc>> = named_and_seeded.into_iter().map(|(_, t)| t).collect();
    // Every named edge, and a quarter of the seeded spread: the side-by-side property test covers
    // the rest of the space while chrono is here; this file is what stays after it goes.
    let bases: Vec<DateTime<Utc>> = instants
        .iter()
        .enumerate()
        .filter(|(i, _)| *i < named_count || i % 4 == 0)
        .map(|(_, t)| *t)
        .collect();
    let operands = corpus_numbers::operand_durations();
    let mut add = Vec::new();
    for t in &bases {
        for d in &operands {
            add.push(json!({
                "t": instant(*t),
                "d": delta(*d),
                "add": opt_instant(t.checked_add_signed(*d)),
                "sub": opt_instant(t.checked_sub_signed(*d)),
            }));
        }
    }
    let mut rng = corpus::Rng::new(0x5EED_0003);
    let mut pairs: Vec<(DateTime<Utc>, DateTime<Utc>)> = Vec::new();
    let named = &instants[..named_count];
    for a in named {
        for b in named {
            pairs.push((*a, *b));
        }
    }
    for _ in 0..600 {
        let a = instants[rng.range(0, instants.len() as i64 - 1) as usize];
        let b = instants[rng.range(0, instants.len() as i64 - 1) as usize];
        pairs.push((a, b));
    }
    let since: Vec<Value> = pairs
        .into_iter()
        .map(|(a, b)| {
            json!({
                "a": instant(a),
                "b": instant(b),
                "d": delta(a.signed_duration_since(b)),
                "cmp": a.cmp(&b) as i8,
            })
        })
        .collect();
    let mut date_add = Vec::new();
    for t in &instants[..named_count] {
        for d in &operands {
            let r = t.date_naive().checked_add_signed(*d);
            date_add.push(json!({
                "from": instant(*t),
                "d": delta(*d),
                "result": r.map(|x| x.to_string()),
            }));
        }
    }
    json!({ "add": add, "since": since, "date_add": date_add })
}

/// `constructors.json`: integer and civil constructors at their validity edges, and the constants.
pub fn constructors() -> Value {
    let from_timestamp: Vec<Value> = corpus_numbers::timestamp_parts()
        .into_iter()
        .map(|(s, n)| json!({ "secs": s, "nanos": n, "result": opt_instant(DateTime::from_timestamp(s, n)) }))
        .collect();
    let from_millis: Vec<Value> = corpus_numbers::epoch_integers()
        .into_iter()
        .map(|ms| json!({ "ms": ms, "result": opt_instant(DateTime::from_timestamp_millis(ms)) }))
        .collect();
    let from_nanos: Vec<Value> = corpus_numbers::epoch_integers()
        .into_iter()
        .map(|ns| json!({ "ns": ns, "result": instant(Utc.timestamp_nanos(ns)) }))
        .collect();
    let ymd_hms: Vec<Value> = corpus_numbers::civil_inputs()
        .into_iter()
        .map(|(y, m, d, h, mi, s)| {
            let r = Utc.with_ymd_and_hms(y, m, d, h, mi, s).single();
            let date = NaiveDate::from_ymd_opt(y, m, d);
            let and_hms = date
                .and_then(|x| x.and_hms_opt(h, mi, s))
                .map(|n| n.and_utc());
            json!({
                "y": y, "m": m, "d": d, "h": h, "mi": mi, "s": s,
                "result": opt_instant(r),
                "date": date.map(|x| x.to_string()),
                "and_hms": opt_instant(and_hms),
            })
        })
        .collect();
    json!({
        "from_timestamp": from_timestamp,
        "from_millis": from_millis,
        "from_nanos": from_nanos,
        "ymd_hms": ymd_hms,
        "consts": {
            "min_utc": instant(DateTime::<Utc>::MIN_UTC),
            "max_utc": instant(DateTime::<Utc>::MAX_UTC),
            "unix_epoch": instant(DateTime::UNIX_EPOCH),
            "default": instant(DateTime::<Utc>::default()),
        },
    })
}
