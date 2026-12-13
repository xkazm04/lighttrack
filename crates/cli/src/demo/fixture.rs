//! SYNTHETIC test fixture: three real, long-closed kubernetes issues (ids and `updated_at` as GitHub
//! reports them) by two made-up targets, with invented outputs and verdicts shaped so that every
//! branch the demo has is exercised — a fenced output, an unpriced target, a kind miss, a sig miss,
//! and a judge that disagrees with the maintainers once (so κ is defined and below 1).
//!
//! Not the recorded run and never bundled: it exists only for tests.

use super::pack::{parse, Loaded, Pack};

pub(crate) const CASE: &str = r#"{
  "schema": "lighttrack-case/1",
  "name": "issue-triage",
  "source": { "kind": "github-issues", "repo": "kubernetes/kubernetes" },
  "selection": { "rule": "SYNTHETIC FIXTURE", "selected_at": "2026-12-01T00:00:00Z" },
  "taxonomy": { "kinds": ["bug", "feature"], "sigs": ["node", "cli", "api-machinery", "storage"] },
  "input_template": "Title: {title}\n\n{body}",
  "max_body_chars": 40,
  "system_prompt": "Triage this kubernetes issue. Answer JSON {kind, sig, reason}.",
  "items": [
    { "id": "1000", "updated_at": "2014-08-27T21:15:45Z", "expected": { "kind": "bug", "sigs": ["node"] } },
    { "id": "2000", "updated_at": "2015-02-11T02:21:42Z", "expected": { "kind": "feature", "sigs": ["cli", "api-machinery"] } },
    { "id": "3000", "updated_at": "2015-08-04T20:09:31Z", "expected": { "kind": "feature", "sigs": ["api-machinery"] } }
  ]
}"#;

pub(crate) const RUBRIC: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../cases/issue-triage/rubric.json"
));

pub(crate) const RECORDING: &str = r#"{
  "schema": "lighttrack-case-recording/1",
  "case": "issue-triage",
  "recorded_at": "2026-12-10T09:30:00Z",
  "lighttrack": { "version": "0.0.7", "sha": "fixture0" },
  "judge": "anthropic/claude-fable-5-2",
  "provenance": "recorded",
  "targets": [
    { "id": "claude/opus@low", "provider": "claude", "model": "opus", "effort": "low" },
    { "id": "codex/gpt-5@low", "provider": "codex", "model": "gpt-5", "effort": "low" }
  ],
  "results": [
    { "item": "1000", "target": "claude/opus@low", "output": "{\"kind\":\"bug\",\"sig\":\"node\",\"reason\":\"pods\"}",
      "latency_ms": 2100, "usage": { "input": 812, "output": 64 }, "cost_usd": 0.003,
      "verdict": { "overall": 1.0, "pass": true, "dimensions": { "wellformed": 1.0, "kind": 1.0, "triage_correct": 1.0 }, "judge_cost_usd": 0.004 } },
    { "item": "2000", "target": "claude/opus@low", "output": "{\"kind\":\"feature\",\"sig\":\"cli\",\"reason\":\"kubectl\"}",
      "latency_ms": 1800, "usage": { "input": 900, "output": 60 }, "cost_usd": 0.002,
      "verdict": { "overall": 1.0, "pass": true, "dimensions": { "wellformed": 1.0, "kind": 1.0, "triage_correct": 1.0 } } },
    { "item": "3000", "target": "claude/opus@low", "output": "{\"kind\":\"bug\",\"sig\":\"api-machinery\",\"reason\":\"defaulting\"}",
      "latency_ms": 2500, "usage": { "input": 700, "output": 70 }, "cost_usd": 0.004,
      "verdict": { "overall": 0.2, "pass": false, "dimensions": { "wellformed": 1.0, "kind": 0.0, "triage_correct": 0.0 } } },
    { "item": "1000", "target": "codex/gpt-5@low", "output": "```json\n{\"kind\":\"bug\",\"sig\":\"storage\",\"reason\":\"labels\"}\n```",
      "latency_ms": 5200, "usage": { "input": 812, "output": 90 },
      "verdict": { "overall": 0.9, "pass": true, "dimensions": { "wellformed": 0.5, "kind": 1.0, "triage_correct": 1.0 } } },
    { "item": "2000", "target": "codex/gpt-5@low", "output": "{\"kind\":\"feature\",\"sig\":\"api-machinery\",\"reason\":\"objects\"}",
      "latency_ms": 4100, "usage": { "input": 900, "output": 80 },
      "verdict": { "overall": 1.0, "pass": true, "dimensions": { "wellformed": 1.0, "kind": 1.0, "triage_correct": 1.0 } } },
    { "item": "3000", "target": "codex/gpt-5@low", "output": "{\"kind\":\"feature\",\"sig\":\"api-machinery\",\"reason\":\"REST\"}",
      "latency_ms": 3900, "usage": { "input": 700, "output": 75 },
      "verdict": { "overall": 1.0, "pass": true, "dimensions": { "wellformed": 1.0, "kind": 1.0, "triage_correct": 1.0 } } }
  ]
}"#;

pub(crate) fn pack_loaded() -> Loaded {
    parse(CASE, RUBRIC, RECORDING).expect("fixture parses")
}

pub(crate) fn pack() -> Pack {
    match pack_loaded() {
        Loaded::Ready(p) => *p,
        Loaded::Pending(why) => panic!("fixture is pending: {why}"),
    }
}
