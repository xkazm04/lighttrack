//! SYNTHETIC schema /2 fixture: two of the /1 fixture's items by its two targets, judged by two
//! judges — the primary reading the issue only, the second reading a context file through
//! `context_file`. The second judge has no verdict on one row (it failed there), which the seeding
//! must skip rather than invent. Written to a temp dir so the on-disk loader is what reads it.
//!
//! Not the recorded run and never bundled: it exists only for tests.

use std::path::PathBuf;

use super::fixture;
use super::pack::{Loaded, Pack};
use super::pack_files::load_dir;

pub(crate) const CASE: &str = r#"{
  "schema": "lighttrack-case/1",
  "name": "issue-triage",
  "source": { "kind": "github-issues", "repo": "kubernetes/kubernetes" },
  "selection": { "rule": "SYNTHETIC FIXTURE", "selected_at": "2026-12-01T00:00:00Z" },
  "input_template": "Title: {title}\n\n{body}",
  "max_body_chars": 40,
  "system_prompt": "Triage this kubernetes issue. Answer JSON {kind, sig, reason}.",
  "items": [
    { "id": "1000", "updated_at": "2014-08-27T21:15:45Z", "expected": { "kind": "bug", "sigs": ["node"] } },
    { "id": "2000", "updated_at": "2015-02-11T02:21:42Z", "expected": { "kind": "feature", "sigs": ["cli"] } }
  ]
}"#;

pub(crate) const RECORDING: &str = r#"{
  "schema": "lighttrack-case-recording/2",
  "case": "issue-triage",
  "recorded_at": "2026-12-14T09:30:00Z",
  "lighttrack": { "version": "0.0.10", "sha": "fixture2" },
  "judge": "anthropic/claude-fable-5-2",
  "provenance": "recorded",
  "judges": [
    { "key": "issue-only", "judge": "anthropic/claude-fable-5-2", "rubric": "judges/issue-only.json",
      "label": "reads the issue only",
      "repeatability": { "repeats": 3, "items": 4, "flipped": 1, "flip_rate": 0.25 } },
    { "key": "sig-map", "judge": "anthropic/claude-fable-5-2", "rubric": "judges/sig-map.json",
      "label": "also reads the SIG ownership map" }
  ],
  "targets": [
    { "id": "claude/opus@low", "provider": "claude", "model": "opus", "effort": "low" },
    { "id": "codex/gpt-5@low", "provider": "codex", "model": "gpt-5", "effort": "low" }
  ],
  "results": [
    { "item": "1000", "target": "claude/opus@low", "output": "{\"kind\":\"bug\",\"sig\":\"node\",\"reason\":\"pods\"}",
      "latency_ms": 2100, "cost_usd": 0.003,
      "verdict": { "overall": 1.0, "pass": true, "dimensions": { "kind": 1.0, "triage_correct": 1.0 } },
      "verdicts": { "sig-map": { "overall": 1.0, "pass": true, "dimensions": { "triage_correct": 1.0 }, "judge_cost_usd": 0.004 } } },
    { "item": "2000", "target": "claude/opus@low", "output": "{\"kind\":\"feature\",\"sig\":\"apps\",\"reason\":\"kubectl\"}",
      "latency_ms": 1800, "cost_usd": 0.002,
      "verdict": { "overall": 1.0, "pass": true, "dimensions": { "kind": 1.0, "triage_correct": 1.0 } },
      "verdicts": { "sig-map": { "overall": 0.0, "pass": false, "dimensions": { "triage_correct": 0.0 } } } },
    { "item": "1000", "target": "codex/gpt-5@low", "output": "{\"kind\":\"bug\",\"sig\":\"storage\",\"reason\":\"labels\"}",
      "latency_ms": 5200,
      "verdict": { "overall": 1.0, "pass": true, "dimensions": { "kind": 1.0, "triage_correct": 1.0 } },
      "verdicts": { "sig-map": { "overall": 0.0, "pass": false, "dimensions": { "triage_correct": 0.0 } } } },
    { "item": "2000", "target": "codex/gpt-5@low", "output": "{\"kind\":\"feature\",\"sig\":\"cli\",\"reason\":\"objects\"}",
      "latency_ms": 4100,
      "verdict": { "overall": 1.0, "pass": true, "dimensions": { "kind": 1.0, "triage_correct": 1.0 } } }
  ]
}"#;

pub(crate) const JUDGE_ISSUE_ONLY: &str = r#"{ "name": "fixture-judge-issue-only", "threshold": 0.5,
  "dimensions": [ { "key": "triage_correct", "weight": 2.0, "description": "right kind and sig?" } ] }"#;

pub(crate) const JUDGE_SIG_MAP: &str = r#"{ "name": "fixture-judge-sig-map", "threshold": 0.5,
  "context_file": "../sig-map.md",
  "dimensions": [ { "key": "triage_correct", "weight": 2.0, "description": "right kind and sig?" } ] }"#;

pub(crate) const SIG_MAP: &str = "sig/node (Node): the kubelet and the container runtime.\n";

/// The pack written to a fresh temp dir, with `recording` in place of [`RECORDING`].
pub(crate) fn write_dir(tag: &str, recording: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!(
        "lt-demo-pack2-{tag}-{}-{nanos}",
        std::process::id()
    ));
    let files = [
        ("case.json", CASE),
        ("rubric.json", fixture::RUBRIC),
        ("recording.json", recording),
        ("judges/issue-only.json", JUDGE_ISSUE_ONLY),
        ("judges/sig-map.json", JUDGE_SIG_MAP),
        ("sig-map.md", SIG_MAP),
    ];
    for (rel, text) in files {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(&p, text).expect("write");
    }
    dir
}

pub(crate) fn pack(tag: &str) -> Pack {
    let dir = write_dir(tag, RECORDING);
    let loaded = load_dir(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    match loaded.expect("the /2 fixture parses") {
        Loaded::Ready(p) => *p,
        Loaded::Pending(why) => panic!("fixture is pending: {why}"),
    }
}
