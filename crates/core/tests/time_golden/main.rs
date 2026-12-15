//! The golden guard for LightTrack's time type: every rendering, parse verdict and arithmetic
//! result chrono 0.4.45 produced for a fixed corpus, held against what the code produces now.
//!
//! The data files under `data/` were written by chrono itself (the `time_oracle` test target, which
//! lived until chrono left the workspace) and are never edited by hand. They pin the invariants the
//! chrono replacement promised: the storage bytes `fmt_ts` writes, the JSON wire format, what each
//! parser accepts and the instant it maps a string to, the error text it rejects with, `.format`
//! output, `.timestamp*()` views including negative instants, day bucketing, duration arithmetic at
//! its bounds, leap seconds, and the min/max sentinels.
//!
//! A failure lists the first mismatches by case so the diff can be read without a debugger.

mod checks_arith;
mod checks_parse;
mod checks_values;
mod iut;

use std::path::PathBuf;

use serde_json::Value;

pub fn load(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/time_golden/data")
        .join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name}: {e}"))
}

pub fn rows(v: &Value) -> &Vec<Value> {
    v.as_array().expect("array of cases")
}

pub fn i(v: &Value) -> i64 {
    v.as_i64().unwrap_or_else(|| panic!("not an i64: {v}"))
}

pub fn u(v: &Value) -> u32 {
    u32::try_from(i(v)).expect("u32")
}

pub fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_else(|| panic!("not a string: {v}"))
}

/// An instant written as `{"secs", "nanos"}`.
pub fn instant(v: &Value) -> iut::T {
    let (secs, nanos) = (i(&v["secs"]), u(&v["nanos"]));
    iut::from_parts(secs, nanos).unwrap_or_else(|| panic!("golden instant out of range: {v}"))
}

pub fn opt_instant(v: &Value) -> Option<iut::T> {
    (!v.is_null()).then(|| instant(v))
}

/// A duration written as `{"s": whole seconds toward zero, "ns": signed sub-second}`.
pub fn delta(v: &Value) -> iut::D {
    iut::d_from(i(&v["s"]), i32::try_from(i(&v["ns"])).expect("i32"))
}

pub fn opt_delta(v: &Value) -> Option<iut::D> {
    (!v.is_null()).then(|| delta(v))
}

pub fn show_t(t: Option<iut::T>) -> String {
    t.map_or("None".into(), |t| format!("{:?}", iut::parts(t)))
}

pub fn show_d(d: Option<iut::D>) -> String {
    d.map_or("None".into(), |d| format!("{:?}", iut::d_parts(d)))
}

/// Collects mismatches and fails once, with the first few spelled out.
#[derive(Default)]
pub struct Report {
    cases: usize,
    misses: Vec<String>,
}

impl Report {
    pub fn check<A: PartialEq + std::fmt::Debug>(&mut self, case: &str, got: A, want: A) {
        self.cases += 1;
        if got != want {
            self.misses
                .push(format!("{case}: got {got:?}, chrono said {want:?}"));
        }
    }

    pub fn finish(self, what: &str) {
        assert!(self.cases > 0, "{what}: the golden file had no cases");
        let shown: Vec<&String> = self.misses.iter().take(25).collect();
        assert!(
            self.misses.is_empty(),
            "{what}: {} of {} checks differ from chrono:\n{}",
            self.misses.len(),
            self.cases,
            shown
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}
