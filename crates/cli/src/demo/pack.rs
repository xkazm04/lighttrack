//! The pack `lt demo` replays, parsed into the few fields the demo reads (schemas in
//! `cases/README.md`): `case.json`, `rubric.json` and `recording.json`, plus (schema
//! `lighttrack-case-recording/2`) each judge's rubric and the files it names. Where the files come
//! from is `pack_files`.

use anyhow::{bail, Context, Result};

use super::pack_json::{parse_case, parse_recording};
use super::pack_judges::{check_verdicts, parse_judges, Judge};
use serde_json::Value;

/// Reads one pack file by its normalized path relative to the case directory.
pub(crate) type Reader<'a> = &'a dyn Fn(&str) -> Result<String>;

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
    /// The primary judge's verdict.
    pub(crate) verdict: Verdict,
    /// Schema /2: every other judge's verdict on the same answer, keyed by `judges[].key`.
    pub(crate) verdicts: Vec<(String, Verdict)>,
}

impl Row {
    pub(crate) fn verdict_of(&self, judge_key: &str) -> Option<&Verdict> {
        self.verdicts
            .iter()
            .find(|(k, _)| k == judge_key)
            .map(|(_, v)| v)
    }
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
    /// Schema /2's `judges[]`, the primary first; empty for a /1 pack (one judge, no rubric file).
    pub(crate) judges: Vec<Judge>,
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
        rubric_weight(&self.rubric, key)
    }

    /// More than one judge reads the same answers, so a label must serve every judge's rubric.
    pub(crate) fn multi_judge(&self) -> bool {
        self.judges.len() > 1
    }
}

pub(crate) fn rubric_dimension<'a>(rubric: &'a Value, key: &str) -> Option<&'a Value> {
    rubric
        .get("dimensions")
        .and_then(Value::as_array)?
        .iter()
        .find(|d| d.get("key").and_then(Value::as_str) == Some(key))
}

pub(crate) fn rubric_weight(rubric: &Value, key: &str) -> f64 {
    rubric_dimension(rubric, key)
        .and_then(|d| d.get("weight").and_then(Value::as_f64))
        .unwrap_or(1.0)
}

/// The rubric's dimensions a model does not judge.
pub(crate) fn mechanical_dimensions(rubric: &Value) -> impl Iterator<Item = &Value> {
    rubric
        .get("dimensions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|d| {
            d.get("kind")
                .and_then(Value::as_str)
                .is_some_and(|k| k != "llm")
        })
}

/// A pack, or the reason this build carries none (the placeholder files a release ships before the
/// Lab run is exported).
pub(crate) enum Loaded {
    Ready(Box<Pack>),
    Pending(String),
}

/// A pack with no files beside the three: enough for schema /1.
#[cfg(test)]
pub(crate) fn parse(case: &str, rubric: &str, recording: &str) -> Result<Loaded> {
    parse_with(case, rubric, recording, &|p: &str| {
        bail!("the pack carries no file '{p}'")
    })
}

pub(crate) fn parse_with(
    case: &str,
    rubric: &str,
    recording: &str,
    read: Reader,
) -> Result<Loaded> {
    let case: Value = serde_json::from_str(case).context("case.json is not JSON")?;
    let rubric: Value = serde_json::from_str(rubric).context("rubric.json is not JSON")?;
    let rec: Value = serde_json::from_str(recording).context("recording.json is not JSON")?;
    expect_schema(&case, "case.json", &[SCHEMA_CASE])?;
    let v2 = expect_schema(&rec, "recording.json", &[SCHEMA_REC_V1, SCHEMA_REC_V2])? == 1;
    if let Some(why) =
        pending(&case, "case.json", "items").or(pending(&rec, "recording.json", "results"))
    {
        return Ok(Loaded::Pending(why));
    }
    let case = parse_case(&case).context("case.json")?;
    let recording = parse_recording(&rec, v2).context("recording.json")?;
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
    let judges = if v2 {
        let mut judges = parse_judges(&rec, &recording.judge, read).context("recording.json")?;
        // Every judge scored answers the benchmark's mechanical checks had also scored. Carrying
        // those checks on its rubric lets the server compare the judge with a check alone; a judge
        // is never shown them, so its prompt is what it was.
        judges.iter_mut().for_each(|j| j.add_checks(&rubric));
        check_verdicts(&judges, &recording.results).context("recording.json")?;
        judges
    } else {
        Vec::new()
    };
    Ok(Loaded::Ready(Box::new(Pack {
        case,
        rubric,
        recording,
        judges,
    })))
}

const SCHEMA_CASE: &str = "lighttrack-case/1";
const SCHEMA_REC_V1: &str = "lighttrack-case-recording/1";
const SCHEMA_REC_V2: &str = "lighttrack-case-recording/2";

/// The index into `accepted` of the file's schema.
fn expect_schema(v: &Value, file: &str, accepted: &[&str]) -> Result<usize> {
    let got = v.get("schema").and_then(Value::as_str);
    match accepted.iter().position(|a| Some(*a) == got) {
        Some(i) => Ok(i),
        None if accepted.len() == 1 => {
            bail!("{file}: schema {got:?}, expected \"{}\"", accepted[0])
        }
        None => bail!("{file}: schema {got:?}, expected one of {accepted:?}"),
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
