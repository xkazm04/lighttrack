//! The best rule with no model on the items a judge was just calibrated on
//! ([`lighttrack_core::rule_baseline`]). Nothing here calls anything: the mechanical dimensions were
//! scored while judging, and the expected values are in the set.

use serde_json::{json, Value};

use lighttrack_core::rule_baseline::CHECK_PREFIX;
use lighttrack_core::{
    best_rule_baseline, expected_rules, BaselineRow, CalibrationItem, Rubric, RuleBaseline,
};

use crate::calibrate_repeat::ItemRuns;

/// Scores come from the FIRST run, the one κ is measured on. An item whose judge call failed is in
/// neither.
pub(crate) fn measure(
    items: &[CalibrationItem],
    runs: &[ItemRuns],
    rubric: Option<&Rubric>,
    threshold: f64,
) -> Option<RuleBaseline> {
    let checks: Vec<&str> = rubric
        .into_iter()
        .flat_map(|r| &r.dimensions)
        .filter(|d| d.kind.is_mechanical())
        .map(|d| d.key.as_str())
        .collect();
    let named = items.iter().all(|it| case_of_note(it).is_some());
    let rows: Vec<BaselineRow> = items
        .iter()
        .zip(runs)
        .enumerate()
        .filter_map(|(i, (it, run))| {
            let j = run.first()?.as_ref().ok()?;
            let mut rules: Vec<(String, bool)> = checks
                .iter()
                .filter_map(|k| {
                    let v = j.dims.iter().find(|(d, _)| d == k)?.1?;
                    Some((format!("{CHECK_PREFIX}{k}"), v >= threshold))
                })
                .collect();
            if let Some(want) = it.expected.as_deref() {
                rules.extend(expected_rules(want, &it.output));
            }
            // Items that share an input are one case: their verdicts rise and fall together.
            let cluster = case_of_note(it).filter(|_| named).unwrap_or(&it.input);
            Some(BaselineRow {
                subject: format!("item:{i}"),
                cluster: cluster.to_string(),
                human_pass: it.human_score >= threshold,
                judge_pass: j.overall >= threshold,
                rules,
            })
        })
        .collect();
    best_rule_baseline(&rows, None)
}

/// `"<case>|<target>"` names its case. A note without the separator is a person's remark.
fn case_of_note(it: &CalibrationItem) -> Option<&str> {
    let (case, _) = it.note.as_deref()?.split_once('|')?;
    Some(case.trim()).filter(|c| !c.is_empty())
}

/// The sentence for the summary, when there is something to warn about.
pub(crate) fn message(b: &RuleBaseline, rubric: Option<&Rubric>) -> Option<String> {
    b.message(rubric.map(|r| r.hide_expected))
}

/// `baseline` in `--report`, in the shape the API's trust answer gives it.
pub(crate) fn json(b: &RuleBaseline, rubric: Option<&Rubric>) -> Value {
    let mut v = json!(b);
    v["standing"] = json!(b.standing());
    if let Some(m) = message(b, rubric) {
        v["message"] = json!(m);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calibrate_judge::Judged;

    fn rubric() -> Rubric {
        serde_json::from_value(json!({ "name": "r", "dimensions": [
            { "key": "kind", "description": "k", "kind": "exact", "check": { "path": "/kind" } },
            { "key": "right", "description": "would a maintainer accept it" },
        ]}))
        .expect("rubric")
    }

    /// `n` items in pairs that share an input. People pass two in three, the `kind` check agrees
    /// with them everywhere, and the judge misses every seventh.
    fn set(
        n: usize,
        note: impl Fn(usize) -> Option<String>,
    ) -> (Vec<CalibrationItem>, Vec<ItemRuns>) {
        (0..n)
            .map(|i| {
                let human = i % 3 != 0;
                let judge = human ^ (i % 7 == 0);
                let score = |pass: bool| if pass { 1.0 } else { 0.0 };
                let item = CalibrationItem {
                    input: format!("issue {}", i / 2),
                    output: json!({ "kind": if human { "bug" } else { "docs" } }).to_string(),
                    context: None,
                    expected: Some("bug".into()),
                    human_score: score(human),
                    note: note(i),
                };
                let run = |kind: f64| {
                    Ok(Judged {
                        overall: score(judge),
                        cost: 0.0,
                        dims: vec![
                            ("kind".into(), Some(kind)),
                            ("right".into(), Some(score(judge))),
                        ],
                        reasoning: None,
                    })
                };
                // Run 2 contradicts run 1, and must not be read.
                (item, vec![run(score(human)), run(score(!human))])
            })
            .unzip()
    }

    #[test]
    fn the_first_runs_mechanical_dimension_is_the_rule() {
        let (items, runs) = set(60, |_| None);
        let r = rubric();
        let b = measure(&items, &runs, Some(&r), 0.7).expect("baseline");
        // Ties with `expected:*`: the rubric's own check is listed first.
        assert_eq!((b.rule.as_str(), b.kappa, b.n), ("check:kind", 1.0, 60));
        let v = json(&b, Some(&r));
        assert_eq!(v["standing"], "no_better");
        let m = v["message"].as_str().expect("message");
        assert!(
            m.starts_with("No better than a rule: the `kind` check"),
            "{m}"
        );
        assert!(m.contains("hide_expected"), "{m}");
    }

    #[test]
    fn freeform_criteria_are_compared_on_the_expected_value() {
        let (items, runs) = set(60, |_| None);
        let b = measure(&items, &runs, None, 0.7).expect("baseline");
        assert_eq!(b.rule, "expected:json_value");
        let m = message(&b, None).expect("message");
        assert!(!m.contains("hide_expected"), "no rubric to set it on: {m}");
    }

    #[test]
    fn a_failed_judge_call_is_left_out_and_under_thirty_pairs_is_no_baseline() {
        let (items, mut runs) = set(31, |_| None);
        runs[4] = vec![Err("timeout".into())];
        let b = measure(&items, &runs, None, 0.7).expect("baseline");
        assert_eq!(b.n, 30);
        runs[5] = vec![Err("timeout".into())];
        assert!(measure(&items, &runs, None, 0.7).is_none());
    }

    /// The interval resamples cases: by the note's case when every item names one, else by input.
    /// One remark among them and the notes are not a naming scheme.
    #[test]
    fn items_are_grouped_by_the_notes_case_only_when_every_note_names_one() {
        let interval = |note: fn(usize) -> Option<String>| {
            let (items, runs) = set(60, note);
            let b = measure(&items, &runs, None, 0.7).expect("baseline");
            (b.lo, b.hi)
        };
        let by_input = interval(|_| None);
        assert_eq!(by_input, interval(|i| Some(format!("issue {}|t", i / 2))));
        assert_ne!(by_input, interval(|i| Some(format!("issue {}|t", i / 6))));
        assert_eq!(
            by_input,
            interval(|i| Some(if i == 9 {
                "odd".into()
            } else {
                format!("issue {}|t", i / 6)
            }))
        );
    }
}
