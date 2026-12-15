//! The fold on Lab #1 (`cases/issue-triage/lab1/`): 36 issues, four targets, one recorded run.
//!
//! The triples are (issue, target, correct), where *correct* is the maintainers' triage read
//! through the same comparator an outcome policy uses — predicted `kind` equals the expected kind
//! and predicted `sig` is one of the expected sigs (`cases/README.md`). `judge_check` is raised on
//! a cell where the recorded judge verdict's `pass` disagrees with that.

use serde_json::{json, Value};

use super::*;
use crate::{score_against_reference, PolicyRule};

const CASE: &str = include_str!("../../../../cases/issue-triage/lab1/case.json");
const RECORDING: &str = include_str!("../../../../cases/issue-triage/lab1/recording.json");
const SOURCE: &str = "outcome:github-labels@v1";

fn rule() -> PolicyRule {
    serde_json::from_value(json!({
        "signals": { "labels_applied": "reference" },
        "reference": [
            { "answer_ptr": "/kind", "ref_ptr": "/kind", "op": "normalized_equal" },
            { "answer_ptr": "/sig", "ref_ptr": "/sigs", "op": "member_of" },
        ],
    }))
    .expect("the Lab rule parses")
}

/// One observation per recorded (issue, target), in `case.json` item order.
fn lab_observations() -> Vec<CaseObservation> {
    let case: Value = serde_json::from_str(CASE).expect("case.json");
    let rec: Value = serde_json::from_str(RECORDING).expect("recording.json");
    let items = case["items"].as_array().expect("items");
    let rule = rule();
    rec["results"]
        .as_array()
        .expect("results")
        .iter()
        .map(|r| {
            let item = r["item"].as_str().expect("item");
            let pos = items
                .iter()
                .position(|i| i["id"] == item)
                .expect("a selected item");
            let correct = score_against_reference(&rule, &r["output"], &items[pos]["expected"])
                .expect("comparable");
            let judged = r["verdict"]["pass"].as_bool().expect("verdict.pass");
            CaseObservation {
                case: pos as u32 + 1,
                case_id: Some(item.to_string()),
                target: r["target"].as_str().expect("target").to_string(),
                pass: correct,
                judge_check: (judged != correct).then(|| SOURCE.to_string()),
            }
        })
        .collect()
}

fn ids(stats: &CaseStats, want: impl Fn(&CaseStat) -> bool) -> Vec<String> {
    let mut v: Vec<String> = stats
        .cases
        .iter()
        .filter(|c| want(c))
        .filter_map(|c| c.id.clone())
        .collect();
    v.sort();
    v
}

#[test]
fn lab_one_has_17_separating_4_hard_and_15_saturated_cases() {
    let obs = lab_observations();
    assert_eq!(obs.len(), 144);
    let stats = fold(&obs);
    assert_eq!(stats.targets.len(), 4);
    assert_eq!(stats.cases.len(), 36);
    assert_eq!(stats.counts.separating, 17);
    assert_eq!(stats.counts.hard, 4);
    assert_eq!(stats.counts.saturated, 15);
    assert_eq!(stats.counts.unclassified, 0);
    assert_eq!(
        ids(&stats, |c| c.class == Some(CaseClass::Hard)),
        vec!["134970", "142211", "143373", "143789"]
    );
    // One run, so no target can disagree with itself.
    assert!(stats.cases.iter().all(|c| !c.unstable));
}

/// Of the 15 saturated cases 14 retire. The fifteenth, issue 142440, is answered correctly by all
/// four targets and the judge failed two of those answers: retiring it would delete the evidence
/// that the judge is wrong there.
#[test]
fn fourteen_saturated_cases_retire_and_one_is_kept_as_a_judge_check() {
    let stats = fold(&lab_observations());
    let retire = ids(&stats, |c| c.disposition() == Disposition::Retire);
    let kept = ids(&stats, |c| c.disposition() == Disposition::KeepJudgeCheck);
    assert_eq!(retire.len(), 14);
    assert_eq!(kept, vec!["142440"]);
    let c = stats
        .cases
        .iter()
        .find(|c| c.id.as_deref() == Some("142440"))
        .expect("the case");
    assert_eq!(c.judge_check_sources, vec![SOURCE]);
    assert!(c.targets.iter().all(|t| t.passes == t.runs));
}
