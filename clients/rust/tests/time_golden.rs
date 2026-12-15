//! What the SDK puts on the wire for a time, against the record chrono wrote before it left.
//!
//! `OutcomeReport::body` renders `observed_at` itself (nine fractional digits and `Z`), so that call
//! is held here to the bytes chrono wrote for every instant in the golden record. An `LlmEvent`'s
//! `ts` goes through the time type's serde; it is held to chrono's JSON for the same instants.

use std::path::PathBuf;

use lighttrack_client::{OutcomeReport, Timestamp};
use serde_json::Value;

fn instants() -> Vec<Value> {
    // CARGO_MANIFEST_DIR is `<repo>/clients/rust`; the record lives beside core's own golden test.
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/core/tests/time_golden/data/instants.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let rows: Vec<Value> = serde_json::from_str(&text).expect("instants.json is a JSON array");
    assert!(rows.len() > 200, "the record holds {} instants", rows.len());
    rows
}

fn at(row: &Value) -> Timestamp {
    let secs = row["secs"].as_i64().expect("secs");
    let nanos = row["nanos"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .expect("nanos");
    Timestamp::from_timestamp(secs, nanos).expect("a golden instant is in range")
}

#[test]
fn observed_at_is_written_as_chrono_wrote_it() {
    let rows = instants();
    let mut misses = Vec::new();
    for row in &rows {
        let want = row["opts"]["Nanos/true"].as_str().expect("Nanos/true");
        let body = OutcomeReport::event("e-1", "merged")
            .observed_at(at(row))
            .body(None)
            .expect("a valid report");
        if body["observed_at"] != want {
            misses.push(format!(
                "{}: wrote {}, chrono wrote {want}",
                row["name"], body["observed_at"]
            ));
        }
    }
    assert!(
        misses.is_empty(),
        "{} of {}:\n{}",
        misses.len(),
        rows.len(),
        misses.join("\n")
    );
}

#[test]
fn a_timestamp_serializes_as_chrono_serialized_it() {
    let rows = instants();
    let mut misses = Vec::new();
    for row in &rows {
        let want = row["json"].as_str().expect("json");
        let got = serde_json::to_string(&at(row)).expect("a timestamp serializes");
        if got != want {
            misses.push(format!("{}: wrote {got}, chrono wrote {want}", row["name"]));
        }
    }
    assert!(
        misses.is_empty(),
        "{} of {}:\n{}",
        misses.len(),
        rows.len(),
        misses.join("\n")
    );
}
