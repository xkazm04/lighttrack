//! The summary's arithmetic, over rows built by hand.

use super::*;
use lighttrack_core::ModeHit;

fn list() -> FailureTaxonomy {
    serde_json::from_value(json!({
        "id": "t1", "project_id": "p", "name": "agent", "version": 2, "status": "frozen",
        "modes": [
            { "key": "gave-up", "title": "Gave up", "definition": "d",
              "exclusions": [], "example_trace_ids": [] },
            { "key": "wrong-tool", "title": "Wrong tool", "definition": "d",
              "exclusions": [], "example_trace_ids": [] }
        ],
        "frozen_at": "2026-12-01T00:00:00Z", "frozen_by": "key-1"
    }))
    .expect("taxonomy")
}

fn trace(id: &str, day: u32, keys: &[(&str, f64)], random: bool) -> TaggedTrace {
    TaggedTrace {
        trace_id: id.to_string(),
        modes: keys
            .iter()
            .map(|(k, score)| ModeHit {
                key: (*k).to_string(),
                score: *score,
                evidence_span_id: None,
            })
            .collect(),
        none_fit: false,
        seen_at: Timestamp::parse_from_rfc3339(&format!("2026-12-{day:02}T12:00:00Z")).expect("ts"),
        random,
    }
}

fn run(traces: Vec<TaggedTrace>, bucket: Bucket) -> Value {
    let random_admitted = traces.iter().filter(|t| t.random).count() as u64;
    let tagged = TaggedTraces {
        traces,
        random_admitted,
    };
    summarize("p", &list(), &tagged, bucket)
}

fn mode<'a>(v: &'a Value, key: &str) -> &'a Value {
    v["modes"]
        .as_array()
        .and_then(|a| a.iter().find(|m| m["key"] == key))
        .unwrap_or_else(|| panic!("no {key} in {v}"))
}

/// The property the whole screen depends on. Forty suspicious traces that all show the mode join
/// the count and move no share, because they were picked for looking like that.
#[test]
fn suspicion_admitted_traces_never_move_an_estimated_share() {
    let random: Vec<TaggedTrace> = (0..MIN_RANDOM_TRACES)
        .map(|i| {
            let keys: &[(&str, f64)] = if i < 3 { &[("wrong-tool", 0.9)] } else { &[] };
            trace(&format!("r{i}"), 1, keys, true)
        })
        .collect();
    let before = run(random.clone(), Bucket::Day);
    assert_eq!(mode(&before, "wrong-tool")["estimated_share"], 0.1);
    assert_eq!(mode(&before, "gave-up")["estimated_share"], 0.0);

    let mut all = random;
    all.extend((0..40).map(|i| trace(&format!("s{i}"), 2, &[("wrong-tool", 1.0)], false)));
    let after = run(all, Bucket::Day);
    assert_eq!(mode(&after, "wrong-tool")["tagged"], 43);
    assert_eq!(mode(&after, "wrong-tool")["estimated_share"], 0.1);
    assert_eq!(mode(&after, "gave-up")["estimated_share"], 0.0);
    assert_eq!(after["random_traces"], 30);
}

#[test]
fn below_thirty_random_traces_the_share_is_absent_and_the_note_says_why() {
    let mut rows: Vec<TaggedTrace> = (0..MIN_RANDOM_TRACES - 1)
        .map(|i| trace(&format!("r{i}"), 1, &[("wrong-tool", 0.9)], true))
        .collect();
    rows.extend((0..100).map(|i| trace(&format!("s{i}"), 1, &[("wrong-tool", 0.9)], false)));
    let v = run(rows, Bucket::Day);
    assert_eq!(v["random_traces"], 29);
    for m in v["modes"].as_array().expect("modes") {
        assert!(m.get("estimated_share").is_none(), "{m}");
    }
    let note = v["note"].as_str().expect("note");
    assert!(
        note.contains("not a rate") && note.contains("there are 29"),
        "{note}"
    );
}

#[test]
fn a_mode_row_carries_when_it_was_seen_and_its_three_clearest_traces() {
    let v = run(
        vec![
            trace("weak", 9, &[("wrong-tool", 0.2)], false),
            trace("old", 1, &[("wrong-tool", 0.9)], false),
            trace("new", 8, &[("wrong-tool", 0.9)], false),
            trace("mid", 2, &[("wrong-tool", 0.5)], false),
            trace("clean", 2, &[], false),
        ],
        Bucket::Day,
    );
    assert_eq!(v["state"], "tagged");
    assert_eq!((&v["traces_tagged"], &v["clean"]), (&json!(5), &json!(1)));
    assert_eq!(v["modes"][0]["key"], "wrong-tool", "most seen first");
    let m = mode(&v, "wrong-tool");
    assert_eq!(m["example_trace_ids"], json!(["new", "old", "mid"]));
    assert!(m["first_seen"].as_str().unwrap().starts_with("2026-12-01"));
    assert!(m["last_seen"].as_str().unwrap().starts_with("2026-12-09"));
    let never = mode(&v, "gave-up");
    assert_eq!(never["tagged"], 0);
    assert!(never.get("first_seen").is_none(), "{never}");
}

/// 2026-12-07 is a Monday.
#[test]
fn a_week_bucket_starts_on_its_monday() {
    let v = run(
        vec![
            trace("sun", 6, &[("wrong-tool", 1.0)], false),
            trace("mon", 7, &[("wrong-tool", 1.0)], false),
            trace("next-sun", 13, &[("wrong-tool", 1.0)], false),
        ],
        Bucket::Week,
    );
    assert_eq!(
        mode(&v, "wrong-tool")["buckets"],
        json!([
            { "start": "2026-11-30", "count": 1 },
            { "start": "2026-12-07", "count": 2 }
        ])
    );
}

#[test]
fn an_untagged_random_trace_is_disclosed() {
    let tagged = TaggedTraces {
        traces: vec![trace("r", 1, &[("wrong-tool", 1.0)], true)],
        random_admitted: 9,
    };
    let v = summarize("p", &list(), &tagged, Bucket::Day);
    let note = v["note"].as_str().expect("note");
    assert!(
        note.contains("8 traces picked at random have not been"),
        "{note}"
    );
}
