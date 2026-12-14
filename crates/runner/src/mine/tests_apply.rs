//! `spec apply`: what an apply does to a case list, in each of the three places a spec keeps
//! one, and what applying does to a gate (a changed spec has no baseline).

use std::collections::BTreeMap;

use serde_json::{json, Value};

use super::apply::{apply, plan, ApplyArgs};
use super::propose::Proposal;
use super::tests_api::{cli, gate, scratch, spec_text, start};

const SHA: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

/// A proposal over a six-case list: retire 3 (by position) and `old` (by id), add two.
pub(crate) fn proposal(cases: u32) -> Proposal {
    serde_json::from_value(json!({
        "schema": "lighttrack-spec-proposal/1",
        "benchmark": { "id": "bench-1", "name": "triage" },
        "generated_at": "2026-12-14T00:00:00Z",
        "runs": [],
        "stats": { "runs_requested": 5, "label_source": "any", "targets": ["a"], "cases": cases,
                   "counts": { "separating": 0, "hard": 0, "saturated": 2, "unclassified": 0,
                               "judge_check": 0 } },
        "add": [
            { "id": "mined-aaaaaaaaaaaa", "source": { "event": "ev-1", "sha256": SHA },
              "also": ["ev-2"], "rows": 2, "expected": { "kind": "bug", "sigs": ["node"] },
              "tier": "hard", "mined": { "signal": "judge_vs_outcome", "at": "2026-12-14T00:00:00Z",
              "policy": "github-labels@v1" },
              "proof": { "policy": "github-labels@v1", "served": "fail", "reference": "pass",
                         "served_answers": 2 } },
            { "id": "mined-bbbbbbbbbbbb", "source": { "event": "ev-3", "sha256": SHA }, "rows": 1,
              "expected": null, "mined": { "signal": "replay_lost", "at": "2026-12-14T00:00:00Z",
              "replay": "r1" }, "proof": null },
        ],
        "retire": [
            { "case": 3, "class": "saturated", "reason": "saturated", "evidence": [] },
            { "case": 5, "id": "old", "class": "saturated", "reason": "saturated", "evidence": [] },
        ],
        "keep": [],
    }))
    .expect("proposal")
}

fn six() -> Vec<Value> {
    vec![
        json!({ "input": "a" }),
        json!({ "input": "b", "holdout": true }),
        json!({ "input": "c" }),
        json!({ "input": "d" }),
        json!({ "input": "e", "id": "old" }),
        json!({ "input": "f" }),
    ]
}

#[test]
fn a_plan_removes_what_was_retired_and_appends_what_was_added() {
    let p = plan(&six(), &proposal(6), None);
    assert_eq!(p.remove.iter().copied().collect::<Vec<_>>(), [2, 4]);
    assert!(p.skipped.is_empty(), "{:?}", p.skipped);
    let first: BTreeMap<String, Value> = p.add[0].iter().cloned().collect();
    let keys: Vec<&str> = p.add[0].iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        keys,
        ["id", "expected", "source", "tier", "mined"],
        "no input: ids and hashes"
    );
    assert_eq!(
        first["expected"],
        json!(r#"{"kind":"bug","sigs":["node"]}"#)
    );
    assert_eq!(first["source"], json!({ "event": "ev-1", "sha256": SHA }));
    assert_eq!(
        first["mined"],
        json!({ "signal": "judge_vs_outcome", "at": "2026-12-14T00:00:00Z" })
    );
    let second: Vec<&str> = p.add[1].iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(second, ["id", "source", "mined"], "no reference, no tier");
}

#[test]
fn a_plan_refuses_what_it_cannot_do_safely_and_says_so() {
    // The list moved since the proposal was folded: a position no longer names the same case.
    let mut moved = six();
    moved.insert(0, json!({ "input": "new" }));
    let p = plan(&moved, &proposal(6), None);
    assert_eq!(
        p.remove.iter().copied().collect::<Vec<_>>(),
        [5],
        "the id still finds its case"
    );
    assert!(p.skipped[0].contains("retire case 3") && p.skipped[0].contains("give the cases ids"));

    // A holdout case is never removed, by position or by id.
    let mut held = six();
    held[2]["holdout"] = json!(true);
    held[4]["holdout"] = json!("2027-01");
    let p = plan(&held, &proposal(6), None);
    assert!(p.remove.is_empty());
    assert_eq!(
        p.skipped.iter().filter(|s| s.contains("`holdout`")).count(),
        2
    );

    // Applying twice adds nothing twice; an id that is gone is reported.
    let mut again = six();
    again.remove(4);
    again.push(json!({ "id": "mined-aaaaaaaaaaaa", "source": { "event": "ev-1", "sha256": SHA } }));
    again.push(json!({ "id": "other", "source": { "event": "ev-3", "sha256": SHA } }));
    let p = plan(&again, &proposal(7), None);
    assert!(p.add.is_empty());
    assert_eq!(
        p.skipped
            .iter()
            .filter(|s| s.contains("already has this case"))
            .count(),
        2
    );
    assert!(
        p.skipped
            .iter()
            .any(|s| s.contains("('old'): no such case")),
        "{:?}",
        p.skipped
    );

    // --inline writes text only for an entry whose event was read and matched its hash.
    let texts = BTreeMap::from([(
        "mined-aaaaaaaaaaaa".to_string(),
        "scrubbed text".to_string(),
    )]);
    let p = plan(&six(), &proposal(6), Some(&texts));
    assert_eq!(p.add.len(), 1);
    assert_eq!(p.add[0][1], ("input".to_string(), json!("scrubbed text")));
    assert!(p
        .skipped
        .iter()
        .any(|s| s.contains("--inline could not read event ev-3")));
}

pub(crate) fn write_spec(dir: &std::path::Path, text: &str) -> String {
    let path = dir.join("lighttrack.yml");
    std::fs::write(&path, text).expect("write spec");
    path.to_string_lossy().to_string()
}

/// Applying a proposal changes what the spec measures: a baseline written for the old case list
/// is not used, and the gate is unverified. Removing a case can never turn a gate green.
#[test]
fn an_applied_proposal_orphans_the_baseline_and_the_gate_exits_4() {
    let (api, base) = start();
    let dir = scratch("e18");
    let cases = "cases:\n  - { id: keep, input: \"2+2?\", expected: \"4\" }\n  - { id: old, input: \"3+3?\", expected: \"6\" }\n";
    let spec = write_spec(&dir, &spec_text(&base, cases));
    let baseline = dir.join("baseline.json").to_string_lossy().to_string();
    let before = crate::spec::spec_digest(&crate::spec::load(&spec).expect("spec"), "m");
    let (code, _) = gate(&base, &spec, None, Some(&baseline));
    assert_eq!(code, 4, "a first run has nothing to compare against");
    assert!(
        std::path::Path::new(&baseline).exists(),
        "a whole run may become a baseline"
    );

    let mut retire_old = proposal(2);
    retire_old.add.clear();
    retire_old.retire.retain(|r| r.id.is_some());
    let file = dir.join("p.json").to_string_lossy().to_string();
    std::fs::write(&file, serde_json::to_string(&retire_old).expect("json")).expect("write");
    let http = crate::http::client().expect("client");
    apply(
        &cli(&base),
        &http,
        &ApplyArgs {
            proposal: &file,
            spec: &spec,
            inline: false,
        },
    )
    .expect("apply");
    let after = crate::spec::load(&spec).expect("edited spec");
    assert_eq!(after.cases.len(), 1);
    assert_ne!(crate::spec::spec_digest(&after, "m"), before);

    let (code, report) = gate(&base, &spec, Some(&baseline), None);
    assert_eq!(code, 4, "{report}");
    assert_eq!(report["decision"]["verdict"], json!("unverified"));
    let reason = report["decision"]["reason"].as_str().unwrap_or("");
    assert!(reason.contains("recorded for a different spec"), "{reason}");
    // Two benchmarks: the edited spec did not inherit the old one's history.
    assert_eq!(api.benchmarks.lock().unwrap().len(), 2);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn inline_writes_scrubbed_text_and_only_for_an_event_that_matches_its_hash() {
    let (api, base) = start();
    let text = "Reach me at jane.doe@example.com about issue 7";
    {
        let mut ev = api.events.lock().unwrap();
        ev.insert("ev-1".into(), json!({ "id": "ev-1", "input": text }));
        ev.insert(
            "ev-3".into(),
            json!({ "id": "ev-3", "input": "edited since it was mined" }),
        );
    }
    let dir = scratch("inline-text");
    let spec = write_spec(
        &dir,
        &spec_text(&base, "cases:\n  - { input: a, expected: b }\n"),
    );
    let mut p = proposal(1);
    p.retire.clear();
    p.add[0].source.sha256 = crate::spec::sha256_text(text);
    let file = dir.join("p.json").to_string_lossy().to_string();
    std::fs::write(&file, serde_json::to_string(&p).expect("json")).expect("write");
    let http = crate::http::client().expect("client");
    apply(
        &cli(&base),
        &http,
        &ApplyArgs {
            proposal: &file,
            spec: &spec,
            inline: true,
        },
    )
    .expect("apply");
    let after = crate::spec::load(&spec).expect("edited spec");
    assert_eq!(
        after.cases.len(),
        2,
        "ev-3 no longer hashes to what was proposed"
    );
    let mined = &after.cases[1];
    assert!(mined.input.contains("about issue 7"), "{}", mined.input);
    assert!(
        !mined.input.contains("jane.doe@example.com"),
        "{}",
        mined.input
    );
    assert_eq!(mined.source_event_id.as_deref(), Some("ev-1"));
    assert!(
        after.sources.is_empty(),
        "the text is in the file: nothing to fetch"
    );
    std::fs::remove_dir_all(&dir).ok();
}
