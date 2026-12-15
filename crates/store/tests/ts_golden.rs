//! The storage codec against chrono's golden record (`crates/core/tests/time_golden/data`).
//!
//! `fmt_ts` must write the bytes chrono wrote with `(SecondsFormat::Nanos, true)` for every instant in
//! the corpus — SQLite, Postgres and Firestore order and filter by comparing those strings, so one
//! byte of difference between an old row and a new one breaks ordering. `parse_ts` must accept
//! exactly what `DateTime::parse_from_rfc3339` accepted, map it to the same instant, and reject the
//! rest with the same message.

use lighttrack_core::time::Timestamp;
use lighttrack_store::codec::{fmt_ts, parse_ts};
use serde_json::Value;

fn load(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../core/tests/time_golden/data")
        .join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).expect("golden JSON")
}

fn at(v: &Value) -> Timestamp {
    let secs = v["secs"].as_i64().expect("secs");
    let nanos = u32::try_from(v["nanos"].as_i64().expect("nanos")).expect("u32");
    Timestamp::from_timestamp(secs, nanos).expect("golden instant in range")
}

fn parts(t: Timestamp) -> (i64, u32) {
    (t.timestamp(), t.timestamp_subsec_nanos())
}

#[test]
fn fmt_ts_writes_chrono_s_bytes_and_parse_ts_reads_them_back() {
    let doc = load("instants.json");
    let mut misses = Vec::new();
    for row in doc.as_array().expect("rows") {
        let t = at(row);
        let want = row["storage"].as_str().expect("storage");
        let wrote = fmt_ts(t);
        if wrote != want {
            misses.push(format!(
                "{}: wrote {wrote:?}, chrono wrote {want:?}",
                row["name"]
            ));
        }
        // Read back as chrono did: the same instant, or chrono's refusal (a year past 9999 is
        // written with a sign the strict parser does not take).
        let verdict = &row["round_trip"]["storage_rfc3339"];
        match (verdict.get("ok"), parse_ts(want)) {
            (Some(_), Ok(back)) if parts(back) == parts(t) => {}
            (None, Err(e)) => {
                let msg = format!("bad ts {want:?}: {}", verdict["err"].as_str().expect("err"));
                if e.to_string() != msg {
                    misses.push(format!("{want}: error {e}, want {msg}"));
                }
            }
            (v, other) => misses.push(format!("{want}: read back {other:?}, chrono said {v:?}")),
        }
    }
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}

#[test]
fn parse_ts_accepts_and_rejects_what_chrono_did() {
    let doc = load("parse.json");
    let mut misses = Vec::new();
    for row in doc.as_array().expect("rows") {
        let input = row["input"].as_str().expect("input");
        let verdict = &row["rfc3339"];
        let got = parse_ts(input);
        match (verdict.get("ok"), got) {
            (Some(ok), Ok(t)) if parts(t) == parts(at(ok)) => {}
            (None, Err(e)) => {
                let want = format!(
                    "bad ts {input:?}: {}",
                    verdict["err"].as_str().expect("err")
                );
                if e.to_string() != want {
                    misses.push(format!("{input:?}: error {e}, want {want}"));
                }
            }
            (want, got) => misses.push(format!("{input:?}: got {got:?}, chrono said {want:?}")),
        }
    }
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}
