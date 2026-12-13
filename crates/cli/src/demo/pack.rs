//! The issue-triage pack `lt demo` replays: `case.json`, `rubric.json` and `recording.json`,
//! compiled into the binary and parsed into the few fields the demo reads (schemas in
//! `cases/README.md`).
//!
//! `LIGHTTRACK_DEMO_PACK_DIR` (dev/test only) reads the three files from a directory instead, so a
//! freshly exported recording can be smoke-tested before it is bundled into a build.

use anyhow::{bail, Context, Result};

use super::pack_json::{parse_case, parse_recording};
use serde_json::Value;

const CASE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../cases/issue-triage/case.json"
));
const RUBRIC: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../cases/issue-triage/rubric.json"
));
const RECORDING: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../cases/issue-triage/recording.json"
));

pub(crate) const PACK_DIR_ENV: &str = "LIGHTTRACK_DEMO_PACK_DIR";

/// One selected issue and the maintainers' triage of it. Its text is never stored in the pack.
pub(crate) struct Item {
    pub(crate) id: String,
    pub(crate) updated_at: String,
    pub(crate) kind: String,
    pub(crate) sigs: Vec<String>,
}

pub(crate) struct Case {
    pub(crate) name: String,
    pub(crate) repo: String,
    pub(crate) input_template: String,
    pub(crate) max_body_chars: usize,
    /// `case.strip_line_pattern`: prow command lines (`/kind bug`) removed from the body before
    /// truncation, so the input never carries the answer. Absent in older packs.
    pub(crate) strip: Option<regex::Regex>,
    pub(crate) system_prompt: String,
    pub(crate) items: Vec<Item>,
}

pub(crate) struct Target {
    pub(crate) id: String,
    pub(crate) provider: String,
    pub(crate) model: String,
    pub(crate) effort: Option<String>,
}

pub(crate) struct Verdict {
    pub(crate) overall: f64,
    pub(crate) pass: bool,
    pub(crate) dimensions: Vec<(String, f64)>,
    pub(crate) judge_cost_usd: Option<f64>,
}

impl Verdict {
    pub(crate) fn dimension(&self, key: &str) -> Option<f64> {
        self.dimensions.iter().find(|(k, _)| k == key).map(|d| d.1)
    }
}

/// One recorded (item, target) result. Absent keys stay `None`: a missing cost is unpriced.
pub(crate) struct Row {
    pub(crate) item: String,
    pub(crate) target: String,
    pub(crate) output: String,
    pub(crate) latency_ms: Option<u64>,
    pub(crate) usage: Option<Value>,
    pub(crate) cost_usd: Option<f64>,
    pub(crate) verdict: Verdict,
}

pub(crate) struct Recording {
    pub(crate) recorded_at: String,
    pub(crate) version: String,
    pub(crate) sha: String,
    pub(crate) judge: String,
    pub(crate) targets: Vec<Target>,
    pub(crate) results: Vec<Row>,
}

pub(crate) struct Pack {
    pub(crate) case: Case,
    pub(crate) rubric: Value,
    pub(crate) recording: Recording,
}

impl Pack {
    pub(crate) fn rubric_name(&self) -> &str {
        self.rubric
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("issue-triage")
    }

    /// A rubric dimension's weight, which a stored `ScoreDim` must carry.
    pub(crate) fn weight(&self, key: &str) -> f64 {
        self.rubric
            .get("dimensions")
            .and_then(Value::as_array)
            .and_then(|ds| {
                ds.iter()
                    .find(|d| d.get("key").and_then(Value::as_str) == Some(key))
            })
            .and_then(|d| d.get("weight").and_then(Value::as_f64))
            .unwrap_or(1.0)
    }
}

/// A pack, or the reason this build carries none (the placeholder files a release ships before the
/// Lab run is exported).
pub(crate) enum Loaded {
    Ready(Box<Pack>),
    Pending(String),
}

pub(crate) fn load() -> Result<Loaded> {
    match std::env::var(PACK_DIR_ENV) {
        Ok(dir) if !dir.trim().is_empty() => {
            let read = |f: &str| {
                let p = std::path::Path::new(dir.trim()).join(f);
                std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))
            };
            parse(
                &read("case.json")?,
                &read("rubric.json")?,
                &read("recording.json")?,
            )
        }
        _ => parse(CASE, RUBRIC, RECORDING),
    }
}

pub(crate) fn parse(case: &str, rubric: &str, recording: &str) -> Result<Loaded> {
    let case: Value = serde_json::from_str(case).context("case.json is not JSON")?;
    let rubric: Value = serde_json::from_str(rubric).context("rubric.json is not JSON")?;
    let rec: Value = serde_json::from_str(recording).context("recording.json is not JSON")?;
    expect_schema(&case, "case.json", "lighttrack-case/1")?;
    expect_schema(&rec, "recording.json", "lighttrack-case-recording/1")?;
    if let Some(why) =
        pending(&case, "case.json", "items").or(pending(&rec, "recording.json", "results"))
    {
        return Ok(Loaded::Pending(why));
    }
    let case = parse_case(&case).context("case.json")?;
    let recording = parse_recording(&rec).context("recording.json")?;
    for r in &recording.results {
        if !case.items.iter().any(|i| i.id == r.item) {
            bail!(
                "recording.json: result names item '{}', which case.json does not select",
                r.item
            );
        }
        if !recording.targets.iter().any(|t| t.id == r.target) {
            bail!(
                "recording.json: result names target '{}', which is not in `targets`",
                r.target
            );
        }
    }
    Ok(Loaded::Ready(Box::new(Pack {
        case,
        rubric,
        recording,
    })))
}

fn expect_schema(v: &Value, file: &str, want: &str) -> Result<()> {
    match v.get("schema").and_then(Value::as_str) {
        Some(s) if s == want => Ok(()),
        other => bail!("{file}: schema {other:?}, expected \"{want}\""),
    }
}

/// The placeholder a build ships before the Lab run is exported: a `status: "pending: …"` marker, or
/// an empty list where the recorded rows belong.
fn pending(v: &Value, file: &str, list: &str) -> Option<String> {
    if let Some(s) = v.get("status").and_then(Value::as_str) {
        if s.starts_with("pending") {
            return Some(format!("{file} is a placeholder ({s})"));
        }
    }
    let empty = v
        .get(list)
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty);
    empty.then(|| format!("{file} carries no {list}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::fixture;

    #[test]
    fn the_synthetic_fixture_parses_into_three_items_by_two_targets() {
        let Loaded::Ready(p) = fixture::pack_loaded() else {
            panic!("fixture should be ready")
        };
        assert_eq!(p.case.items.len(), 3);
        assert_eq!(p.recording.targets.len(), 2);
        assert_eq!(p.recording.results.len(), 6);
        assert_eq!(p.case.repo, "kubernetes/kubernetes");
        assert_eq!(p.weight("triage_correct"), 2.0);
        // An omitted cost is unpriced, never a zero.
        let codex = p
            .recording
            .results
            .iter()
            .find(|r| r.target == "codex/gpt-5@low");
        assert_eq!(codex.and_then(|r| r.cost_usd), None);
        assert_eq!(
            p.recording.results[0].verdict.dimension("triage_correct"),
            Some(1.0)
        );
    }

    /// The files this build ships before the Lab run exists must read as "not bundled", not as a
    /// parse error or an empty demo.
    #[test]
    fn the_pending_placeholders_read_as_pending() {
        match parse(CASE, RUBRIC, RECORDING).expect("parse") {
            Loaded::Pending(why) => {
                assert!(why.contains("case.json") || why.contains("recording.json"))
            }
            // Once the real pack is bundled the embedded copy is ready; the placeholder text below
            // keeps the pending branch covered either way.
            Loaded::Ready(_) => {}
        }
        let case = r#"{ "schema": "lighttrack-case/1", "name": "issue-triage", "status": "pending: written by scripts/lab/select_issues.py", "items": [] }"#;
        let rec = r#"{ "schema": "lighttrack-case-recording/1", "case": "issue-triage", "status": "pending: written by scripts/lab/export_recording.py", "targets": [], "results": [] }"#;
        let Loaded::Pending(why) = parse(case, fixture::RUBRIC, rec).expect("parse") else {
            panic!("placeholder must be pending")
        };
        assert!(why.contains("select_issues.py"), "{why}");
    }

    #[test]
    fn a_result_naming_an_unknown_item_is_refused() {
        let rec = fixture::RECORDING.replace("\"item\": \"3000\"", "\"item\": \"9\"");
        let err = parse(fixture::CASE, fixture::RUBRIC, &rec)
            .err()
            .expect("refused");
        assert!(err.to_string().contains("'9'"), "{err}");
    }
}
