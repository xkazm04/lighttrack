//! The recorded `cases/issue-triage/lab1` run as test data: 144 judged cells (36 issues × 4 targets)
//! with a human class for each.
//!
//! The "human" here is a rule, not a person: a cell passes when the answer's `kind` equals the
//! maintainers' kind and its `sig` is one of the maintainers' sigs (`case.json`). That makes the
//! golden numbers reproducible from two files in the repository. It is evidence about the
//! arithmetic, and none about how fast or how consistently a person labels.
//!
//! Test support only: compiled for this crate's tests and behind the `lab-fixture` feature, which
//! other crates enable from `[dev-dependencies]`.

use std::collections::BTreeMap;

use serde_json::Value;

const CASE: &str = include_str!("../../../cases/issue-triage/lab1/case.json");
const RECORDING: &str = include_str!("../../../cases/issue-triage/lab1/recording.json");
const RUBRIC: &str = include_str!("../../../cases/issue-triage/lab1/rubric.json");

/// One judged cell of the recording.
#[derive(Debug, Clone)]
pub struct LabCell {
    /// The issue id (`case.json` item id).
    pub item: String,
    /// 1-based position of the issue in `case.json`, the `case_index` a compare run would give it.
    pub case_index: u32,
    pub target: String,
    /// The candidate's answer, verbatim.
    pub output: String,
    /// The judge's overall score, 0..1.
    pub overall: f64,
    /// The judge's own pass flag (overall at the rubric's threshold).
    pub judge_pass: bool,
    pub dimensions: BTreeMap<String, f64>,
    /// The rule-derived human class.
    pub human_pass: bool,
}

/// The whole recording.
#[derive(Debug, Clone)]
pub struct LabFixture {
    /// Canonical judge key, `provider/model`.
    pub judge: String,
    /// The rubric's own pass threshold.
    pub threshold: f64,
    pub targets: Vec<String>,
    /// Issue ids in `case.json` order.
    pub items: Vec<String>,
    pub cells: Vec<LabCell>,
}

impl LabFixture {
    /// Parse the three files. Panics on a malformed fixture: this is test data in the repository.
    pub fn load() -> LabFixture {
        let case: Value = serde_json::from_str(CASE).expect("case.json");
        let rec: Value = serde_json::from_str(RECORDING).expect("recording.json");
        let rubric: Value = serde_json::from_str(RUBRIC).expect("rubric.json");
        let mut expected: BTreeMap<String, (u32, String, Vec<String>)> = BTreeMap::new();
        let mut items = Vec::new();
        for (i, it) in case["items"].as_array().expect("items").iter().enumerate() {
            let id = it["id"].as_str().expect("item id").to_string();
            let sigs = it["expected"]["sigs"]
                .as_array()
                .expect("sigs")
                .iter()
                .filter_map(|s| s.as_str().map(str::to_string))
                .collect();
            let kind = it["expected"]["kind"].as_str().expect("kind").to_string();
            expected.insert(id.clone(), (i as u32 + 1, kind, sigs));
            items.push(id);
        }
        let cells = rec["results"]
            .as_array()
            .expect("results")
            .iter()
            .map(|r| {
                let item = r["item"].as_str().expect("item").to_string();
                let (case_index, kind, sigs) = expected.get(&item).expect("known item");
                let output = r["output"].as_str().expect("output").to_string();
                let answer: Value = serde_json::from_str(&output).unwrap_or(Value::Null);
                let human_pass = answer["kind"].as_str() == Some(kind.as_str())
                    && answer["sig"]
                        .as_str()
                        .is_some_and(|s| sigs.iter().any(|x| x == s));
                let dimensions = r["verdict"]["dimensions"]
                    .as_object()
                    .expect("dimensions")
                    .iter()
                    .filter_map(|(k, v)| v.as_f64().map(|f| (k.clone(), f)))
                    .collect();
                LabCell {
                    item,
                    case_index: *case_index,
                    target: r["target"].as_str().expect("target").to_string(),
                    output,
                    overall: r["verdict"]["overall"].as_f64().expect("overall"),
                    judge_pass: r["verdict"]["pass"].as_bool().expect("pass"),
                    dimensions,
                    human_pass,
                }
            })
            .collect();
        LabFixture {
            judge: rec["judge"].as_str().expect("judge").to_string(),
            threshold: rubric["threshold"].as_f64().expect("threshold"),
            targets: rec["targets"]
                .as_array()
                .expect("targets")
                .iter()
                .filter_map(|t| t["id"].as_str().map(str::to_string))
                .collect(),
            items,
            cells,
        }
    }

    /// One target's cells in case order.
    pub fn target_cells(&self, target: &str) -> Vec<&LabCell> {
        let mut cells: Vec<&LabCell> = self.cells.iter().filter(|c| c.target == target).collect();
        cells.sort_by_key(|c| c.case_index);
        cells
    }

    /// Per-case overall score of `a` minus `b`, in case order.
    pub fn paired_overall(&self, a: &str, b: &str) -> Vec<f64> {
        self.target_cells(a)
            .iter()
            .zip(self.target_cells(b))
            .map(|(x, y)| x.overall - y.overall)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recording_is_144_cells_over_36_issues_and_4_targets() {
        let f = LabFixture::load();
        assert_eq!(f.cells.len(), 144);
        assert_eq!(f.items.len(), 36);
        assert_eq!(f.targets.len(), 4);
        assert_eq!(f.judge, "anthropic/claude-fable-5-2");
        assert_eq!(f.threshold, 0.8);
        // The judge's pass flag is the overall score at the rubric's threshold on every cell, which
        // is what lets a session's strata be read off the stored flag.
        assert!(f
            .cells
            .iter()
            .all(|c| c.judge_pass == (c.overall >= f.threshold)));
        assert_eq!(f.cells.iter().filter(|c| c.human_pass).count(), 100);
        assert_eq!(f.cells.iter().filter(|c| c.judge_pass).count(), 118);
    }
}
