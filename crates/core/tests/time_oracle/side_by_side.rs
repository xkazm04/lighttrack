//! chrono and `lighttrack_core::time` side by side on random input — the property test the golden
//! record cannot be. Deleted with chrono; the golden record is the guard that stays.
//!
//! `LIGHTTRACK_TIME_SEED` / `LIGHTTRACK_TIME_ROUNDS` explore beyond the fixed default.

use chrono::{DateTime, NaiveDate, SecondsFormat as CF, TimeDelta, Utc};
use lighttrack_core::time::{Date, Duration, SecondsFormat as LF, Timestamp};

use crate::corpus::{Rng, FORMATS};

fn seed_and_rounds(default_rounds: usize) -> (u64, usize) {
    let seed = std::env::var("LIGHTTRACK_TIME_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0x51DE_B751);
    let rounds = std::env::var("LIGHTTRACK_TIME_ROUNDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(default_rounds);
    (seed, rounds)
}

const FORMS: [(CF, LF); 5] = [
    (CF::Secs, LF::Secs),
    (CF::Millis, LF::Millis),
    (CF::Micros, LF::Micros),
    (CF::Nanos, LF::Nanos),
    (CF::AutoSi, LF::AutoSi),
];

/// A random `(secs, nanos)` pair: anywhere in the range, near the epoch, or a leap second; with a
/// few percent of invalid parts so the constructors' refusals are compared too.
fn random_parts(rng: &mut Rng) -> (i64, u32) {
    let (min, max) = (
        Timestamp::MIN_UTC.timestamp(),
        Timestamp::MAX_UTC.timestamp(),
    );
    let secs = match rng.range(0, 9) {
        0..=3 => rng.range(min, max),
        4..=6 => rng.range(-4_000_000_000, 8_000_000_000),
        7 => rng.range(min - 100_000, min + 100_000),
        8 => rng.range(max - 100_000, max + 100_000),
        _ => rng.range(-30_000_000, 70_000_000) * 60 + 59,
    };
    let nanos = match rng.range(0, 19) {
        0 => rng.range(1_000_000_000, 2_100_000_000) as u32,
        1..=2 if secs.rem_euclid(60) == 59 => rng.range(1_000_000_000, 1_999_999_999) as u32,
        _ => rng.nanos(),
    };
    (secs, nanos)
}

fn random_delta(rng: &mut Rng) -> (TimeDelta, Duration) {
    let (s, n) = match rng.range(0, 4) {
        0 => (rng.range(-100, 100), rng.nanos()),
        1 => (rng.range(-100_000_000, 100_000_000), rng.nanos()),
        2 => (
            rng.range(-10_000_000_000_000, 10_000_000_000_000),
            rng.nanos(),
        ),
        3 => (
            rng.range(-i64::MAX / 1000 - 1, i64::MAX / 1000),
            rng.nanos(),
        ),
        _ => (rng.range(-3, 3) * 86_400, 0),
    };
    let c = TimeDelta::new(s, n).unwrap_or(TimeDelta::zero());
    let l = Duration::new(s, n).unwrap_or(Duration::zero());
    assert_eq!(
        TimeDelta::new(s, n).is_some(),
        Duration::new(s, n).is_some(),
        "Duration::new({s}, {n})"
    );
    (c, l)
}

fn cparts(t: DateTime<Utc>) -> (i64, u32) {
    (t.timestamp(), t.timestamp_subsec_nanos())
}
fn lparts(t: Timestamp) -> (i64, u32) {
    (t.timestamp(), t.timestamp_subsec_nanos())
}
fn cd(d: TimeDelta) -> (i64, i32) {
    (d.num_seconds(), d.subsec_nanos())
}
fn ld(d: Duration) -> (i64, i32) {
    (d.num_seconds(), d.subsec_nanos())
}

#[test]
fn random_instants_render_and_compute_like_chrono() {
    let (seed, rounds) = seed_and_rounds(200_000);
    let mut rng = Rng::new(seed);
    let mut prev: Option<(DateTime<Utc>, Timestamp)> = None;
    for round in 0..rounds {
        let (secs, nanos) = random_parts(&mut rng);
        let (c, l) = (
            DateTime::from_timestamp(secs, nanos),
            Timestamp::from_timestamp(secs, nanos),
        );
        let ctx = format!("seed {seed:#x} round {round}: ({secs}, {nanos})");
        assert_eq!(c.map(cparts), l.map(lparts), "{ctx} from_timestamp");
        let (Some(c), Some(l)) = (c, l) else { continue };
        for (cf, lf) in FORMS {
            for z in [false, true] {
                assert_eq!(
                    c.to_rfc3339_opts(cf, z),
                    l.to_rfc3339_opts(lf, z),
                    "{ctx} {cf:?}/{z}"
                );
            }
        }
        assert_eq!(
            serde_json::to_string(&c).unwrap(),
            serde_json::to_string(&l).unwrap(),
            "{ctx} json"
        );
        assert_eq!(c.to_rfc3339(), l.to_rfc3339(), "{ctx} rfc3339");
        assert_eq!(c.to_string(), l.to_string(), "{ctx} display");
        assert_eq!(format!("{c:?}"), format!("{l:?}"), "{ctx} debug");
        assert_eq!(c.timestamp_millis(), l.timestamp_millis(), "{ctx} millis");
        assert_eq!(c.timestamp_micros(), l.timestamp_micros(), "{ctx} micros");
        assert_eq!(
            c.timestamp_nanos_opt(),
            l.timestamp_nanos_opt(),
            "{ctx} nanos"
        );
        assert_eq!(
            c.date_naive().to_string(),
            l.date_naive().to_string(),
            "{ctx} date"
        );
        let c_sod = c.date_naive().and_hms_opt(0, 0, 0).unwrap().and_utc();
        assert_eq!(
            cparts(c_sod),
            lparts(l.date_naive().start_of_day()),
            "{ctx} start of day"
        );
        for f in FORMATS {
            assert_eq!(
                c.format(f).to_string(),
                l.format(f).to_string(),
                "{ctx} format {f}"
            );
        }
        let (cdelta, ldelta) = random_delta(&mut rng);
        let dctx = format!("{ctx} ± {:?}", cd(cdelta));
        assert_eq!(
            c.checked_add_signed(cdelta).map(cparts),
            l.checked_add_signed(ldelta).map(lparts),
            "{dctx} +"
        );
        assert_eq!(
            c.checked_sub_signed(cdelta).map(cparts),
            l.checked_sub_signed(ldelta).map(lparts),
            "{dctx} -"
        );
        let cdate = c
            .date_naive()
            .checked_add_signed(cdelta)
            .map(|d| d.to_string());
        let ldate = l
            .date_naive()
            .checked_add_signed(ldelta)
            .map(|d| d.to_string());
        assert_eq!(cdate, ldate, "{dctx} date +");
        if let Some((pc, pl)) = prev {
            assert_eq!(cd(c - pc), ld(l - pl), "{ctx} since previous");
            assert_eq!(c.cmp(&pc), l.cmp(&pl), "{ctx} cmp previous");
        }
        prev = Some((c, l));
    }
}

#[test]
fn random_durations_behave_like_chrono() {
    let (seed, rounds) = seed_and_rounds(200_000);
    let mut rng = Rng::new(seed ^ 0xD0);
    for round in 0..rounds {
        let (c, l) = random_delta(&mut rng);
        let (c2, l2) = random_delta(&mut rng);
        let ctx = format!("seed {seed:#x} round {round}: {:?} {:?}", cd(c), cd(c2));
        assert_eq!(cd(c), ld(l), "{ctx} parts");
        assert_eq!(
            (
                c.num_days(),
                c.num_hours(),
                c.num_minutes(),
                c.num_milliseconds()
            ),
            (
                l.num_days(),
                l.num_hours(),
                l.num_minutes(),
                l.num_milliseconds()
            ),
            "{ctx} nums"
        );
        assert_eq!(
            (c.num_microseconds(), c.num_nanoseconds()),
            (l.num_microseconds(), l.num_nanoseconds()),
            "{ctx}"
        );
        assert_eq!(c.to_string(), l.to_string(), "{ctx} display");
        assert_eq!(cd(c.abs()), ld(l.abs()), "{ctx} abs");
        assert_eq!(cd(-c), ld(-l), "{ctx} neg");
        assert_eq!(c.to_std().ok(), l.to_std().ok(), "{ctx} to_std");
        assert_eq!(
            c.checked_add(&c2).map(cd),
            l.checked_add(&l2).map(ld),
            "{ctx} +"
        );
        assert_eq!(
            c.checked_sub(&c2).map(cd),
            l.checked_sub(&l2).map(ld),
            "{ctx} -"
        );
        let k = rng.range(-1_000, 1_000) as i32;
        assert_eq!(
            c.checked_mul(k).map(cd),
            l.checked_mul(k).map(ld),
            "{ctx} * {k}"
        );
        assert_eq!(
            c.checked_div(k).map(cd),
            l.checked_div(k).map(ld),
            "{ctx} / {k}"
        );
        assert_eq!(c.cmp(&c2), l.cmp(&l2), "{ctx} cmp");
        let v = rng.range(i64::MIN, i64::MAX) >> rng.range(0, 63);
        assert_eq!(
            TimeDelta::try_milliseconds(v).map(cd),
            Duration::try_milliseconds(v).map(ld),
            "ms {v}"
        );
        assert_eq!(
            TimeDelta::try_seconds(v).map(cd),
            Duration::try_seconds(v).map(ld),
            "s {v}"
        );
        assert_eq!(
            TimeDelta::try_days(v).map(cd),
            Duration::try_days(v).map(ld),
            "days {v}"
        );
        assert_eq!(
            cd(TimeDelta::nanoseconds(v)),
            ld(Duration::nanoseconds(v)),
            "ns {v}"
        );
        assert_eq!(
            cd(TimeDelta::microseconds(v)),
            ld(Duration::microseconds(v)),
            "us {v}"
        );
        let ms = rng.range(i64::MIN, i64::MAX) >> rng.range(0, 63);
        let (cm, lm) = (
            DateTime::from_timestamp_millis(ms),
            Timestamp::from_timestamp_millis(ms),
        );
        assert_eq!(cm.map(cparts), lm.map(lparts), "from_millis {ms}");
        assert_eq!(
            cparts(DateTime::from_timestamp_nanos(ms)),
            lparts(Timestamp::from_timestamp_nanos(ms)),
            "from_nanos {ms}"
        );
    }
}

const NOISE: [&str; 16] = [
    " ", "  ", "\t", "Z", "z", "UTC", "utc", "+", "-", ":", ".", "T", "t", "0", "9", "\u{2212}",
];

/// A string near the valid forms: a rendered instant in a random offset and spelling, then maybe
/// damaged.
fn random_text(rng: &mut Rng) -> String {
    let (secs, nanos) = random_parts(rng);
    let Some(t) = DateTime::from_timestamp(secs, nanos) else {
        return format!("{secs}");
    };
    let mut s = match rng.range(0, 3) {
        0 => t.to_rfc3339_opts(FORMS[rng.range(0, 4) as usize].0, rng.range(0, 1) == 0),
        1 => {
            let off = rng.range(-90_000, 90_000) as i32 / 60 * 60;
            // chrono itself panics rendering a local time past its range, so stay a day inside.
            let inside = (secs - Timestamp::MIN_UTC.timestamp()).abs() > 86_400
                && (Timestamp::MAX_UTC.timestamp() - secs).abs() > 86_400;
            match chrono::FixedOffset::east_opt(off).filter(|_| inside) {
                Some(o) => t.with_timezone(&o).to_rfc3339_opts(CF::AutoSi, false),
                None => t.to_rfc3339(),
            }
        }
        2 => t.date_naive().to_string(),
        _ => format!("{t}"),
    };
    for _ in 0..rng.range(0, 3) {
        let chars: Vec<char> = s.chars().collect();
        let at = rng.range(0, chars.len() as i64) as usize;
        let noise = NOISE[rng.range(0, NOISE.len() as i64 - 1) as usize];
        // Insert, delete or replace one character.
        let (resume, insert) = match rng.range(0, 2) {
            0 => (at, Some(noise)),
            1 => (at + 1, None),
            _ => (at + 1, Some(noise)),
        };
        let mut out: String = chars[..at].iter().collect();
        out.push_str(insert.unwrap_or(""));
        out.extend(chars.iter().skip(resume));
        s = out;
    }
    s
}

#[test]
fn random_strings_parse_like_chrono() {
    let (seed, rounds) = seed_and_rounds(200_000);
    let mut rng = Rng::new(seed ^ 0x57);
    for round in 0..rounds {
        let s = random_text(&mut rng);
        let ctx = format!("seed {seed:#x} round {round}: {s:?}");
        let c = DateTime::parse_from_rfc3339(&s)
            .map(|t| cparts(t.with_timezone(&Utc)))
            .map_err(|e| e.to_string());
        let l = Timestamp::parse_from_rfc3339(&s)
            .map(lparts)
            .map_err(|e| e.to_string());
        assert_eq!(c, l, "{ctx} rfc3339");
        let c = s
            .parse::<DateTime<Utc>>()
            .map(cparts)
            .map_err(|e| e.to_string());
        let l = s
            .parse::<Timestamp>()
            .map(lparts)
            .map_err(|e| e.to_string());
        assert_eq!(c, l, "{ctx} from_str");
        let doc = serde_json::to_string(&s).unwrap();
        let c = serde_json::from_str::<DateTime<Utc>>(&doc)
            .map(cparts)
            .map_err(|e| e.to_string());
        let l = serde_json::from_str::<Timestamp>(&doc)
            .map(lparts)
            .map_err(|e| e.to_string());
        assert_eq!(c, l, "{ctx} serde");
        let c = NaiveDate::parse_from_str(&s, "%Y-%m-%d")
            .map(|d| d.to_string())
            .map_err(|e| e.to_string());
        let l = Date::parse_ymd(&s)
            .map(|d| d.to_string())
            .map_err(|e| e.to_string());
        assert_eq!(c, l, "{ctx} date");
    }
}
