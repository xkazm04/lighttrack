use std::collections::BTreeMap;

use super::*;
use crate::kappa_interval::Strata;

/// One recording's rows: the answers, the human rule, and the rules a calibration would score.
/// `judge` picks the verdict from a result row.
fn lab_rows(case: &str, recording: &str, judge: impl Fn(&Value) -> f64) -> Vec<BaselineRow> {
    let case: Value = serde_json::from_str(case).expect("case");
    let rec: Value = serde_json::from_str(recording).expect("recording");
    let expected: BTreeMap<&str, &Value> = case["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|i| (i["id"].as_str().expect("id"), &i["expected"]))
        .collect();
    rec["results"]
        .as_array()
        .expect("results")
        .iter()
        .map(|r| {
            let (item, output) = (
                r["item"].as_str().expect("item"),
                r["output"].as_str().expect("output"),
            );
            let exp = expected[item];
            let kind = exp["kind"].as_str().expect("kind");
            let answer = json_in(output).unwrap_or(Value::Null);
            let field = |k: &str| answer[k].as_str().map(norm).unwrap_or_default();
            let sig_ok = exp["sigs"]
                .as_array()
                .expect("sigs")
                .iter()
                .any(|s| s.as_str() == Some(&field("sig")));
            let mut rules: Vec<(String, bool)> = ["kind", "wellformed"]
                .iter()
                .map(|d| {
                    (
                        format!("{CHECK_PREFIX}{d}"),
                        r["verdict"]["dimensions"][d].as_f64() >= Some(0.5),
                    )
                })
                .collect();
            rules.extend(expected_rules(kind, output));
            BaselineRow {
                subject: format!("{item}|{}", r["target"]),
                cluster: item.into(),
                human_pass: field("kind") == kind && sig_ok,
                judge_pass: judge(r) >= 0.5,
                rules,
            }
        })
        .collect()
}

const LAB1: (&str, &str) = (
    include_str!("../../../cases/issue-triage/lab1/case.json"),
    include_str!("../../../cases/issue-triage/lab1/recording.json"),
);
const LAB2: (&str, &str) = (
    include_str!("../../../cases/issue-triage/case.json"),
    include_str!("../../../cases/issue-triage/recording.json"),
);

fn run_judge(r: &Value) -> f64 {
    r["verdict"]["dimensions"]["triage_correct"]
        .as_f64()
        .expect("score")
}

/// The case that motivated this: the judge and the one-word rule are tied, and κ alone said
/// "trusted".
#[test]
fn lab_2s_judge_is_no_better_than_comparing_one_field() {
    let b = best_rule_baseline(&lab_rows(LAB2.0, LAB2.1, run_judge), None).expect("baseline");
    assert_eq!(b.rule, "check:kind");
    assert_eq!((format!("{:.3}", b.kappa), b.n), ("0.807".into(), 288));
    assert_eq!(format!("{:.3}", b.judge_kappa), "0.807");
    assert_eq!(b.standing(), BaselineStanding::NoBetter);
    let m = b.message(Some(false)).expect("warns");
    assert!(
        m.starts_with("No better than a rule: the `kind` check alone"),
        "{m}"
    );
    assert!(m.contains("hide_expected"), "{m}");
}

/// Lab #1's judge was ahead on the point (0.572 against 0.536), so a point comparison stays silent.
#[test]
fn lab_1s_judge_is_ahead_but_not_shown_to_be() {
    let b = best_rule_baseline(&lab_rows(LAB1.0, LAB1.1, run_judge), None).expect("baseline");
    assert_eq!(
        format!("{:.3} {:.3}", b.judge_kappa, b.kappa),
        "0.572 0.536"
    );
    let (lo, hi) = (b.lo.expect("lo"), b.hi.expect("hi"));
    assert!(
        lo < 0.0 && hi > 0.0 && lo > -0.2 && hi < 0.3,
        "[{lo}, {hi}]"
    );
    assert_eq!(b.standing(), BaselineStanding::NotShown);
    assert!(b
        .message(None)
        .expect("warns")
        .starts_with("Not shown to beat a rule yet"));
}

/// Without the rubric's own `kind` check, the expected value in the answer's fields finds the same
/// rule: a calibration of a judge-only rubric is covered too.
#[test]
fn the_expected_value_rule_stands_in_for_a_missing_check() {
    let mut rows = lab_rows(LAB2.0, LAB2.1, run_judge);
    rows.iter_mut()
        .for_each(|r| r.rules.retain(|(n, _)| n.starts_with(EXPECTED_PREFIX)));
    let b = best_rule_baseline(&rows, None).expect("baseline");
    assert_eq!(
        (b.rule.as_str(), format!("{:.3}", b.kappa)),
        ("expected:json_value", "0.807".into())
    );
}

fn synthetic(n: usize, judge_wrong: usize, rule_wrong: usize) -> Vec<BaselineRow> {
    (0..n)
        .map(|i| {
            let human = i % 3 != 0;
            let hit = |wrong: usize| {
                if wrong > 0 && i % wrong == 1 {
                    !human
                } else {
                    human
                }
            };
            BaselineRow {
                subject: format!("s{i}"),
                cluster: format!("c{i}"),
                human_pass: human,
                judge_pass: hit(judge_wrong),
                rules: vec![("check:x".into(), hit(rule_wrong))],
            }
        })
        .collect()
}

#[test]
fn a_judge_well_ahead_of_the_rule_is_not_warned_about() {
    let b = best_rule_baseline(&synthetic(300, 20, 4), None).expect("baseline");
    assert!(b.judge_kappa > 0.8 && b.kappa < 0.6, "{b:?}");
    assert_eq!(b.standing(), BaselineStanding::Beaten);
    assert_eq!(b.message(Some(false)), None);
}

#[test]
fn nothing_is_claimed_from_too_few_pairs_or_a_rule_worse_than_chance() {
    assert_eq!(best_rule_baseline(&synthetic(29, 20, 4), None), None);
    let mut rows = synthetic(60, 20, 0);
    rows.iter_mut().for_each(|r| r.rules[0].1 = !r.human_pass);
    assert_eq!(best_rule_baseline(&rows, None), None);
    rows.iter_mut().for_each(|r| r.rules[0].1 = true);
    assert_eq!(
        best_rule_baseline(&rows, None),
        None,
        "a rule that always passes has no kappa"
    );
}

/// A rule some pairs could not be scored on is compared with the judge on the rest only.
#[test]
fn the_judge_is_measured_on_the_rules_own_pairs() {
    let mut rows = synthetic(90, 10, 7);
    rows.iter_mut().skip(60).for_each(|r| {
        r.rules.clear();
        r.judge_pass = !r.human_pass;
    });
    let b = best_rule_baseline(&rows, None).expect("baseline");
    assert_eq!(b.n, 60);
    assert!(
        b.judge_kappa > 0.5,
        "the 30 wrong verdicts are outside the comparison: {b:?}"
    );
}

#[test]
fn the_same_pairs_give_the_same_interval_in_any_order() {
    let rows = synthetic(120, 10, 8);
    let mut reversed = rows.clone();
    reversed.reverse();
    assert_eq!(
        best_rule_baseline(&rows, None),
        best_rule_baseline(&reversed, None)
    );
}

#[test]
fn expected_rules_read_text_fields_and_json() {
    let says = |e: &str, o: &str| -> Vec<bool> {
        expected_rules(e, o).into_iter().map(|(_, b)| b).collect()
    };
    // [equal, json_value, contained]
    assert_eq!(says("Paris", " paris\n"), [true, false, true]);
    assert_eq!(
        says("bug", "```json\n{\"a\": {\"kind\": \"Bug\"}}\n```"),
        [false, true, true]
    );
    assert_eq!(
        says("bug", "{\"kind\": \"debugging\"}"),
        [false, false, true]
    );
    assert_eq!(says("42", "{\"n\": 42}"), [false, true, true]);
    assert_eq!(
        says("{\"a\":1,\"b\":2}", "{\"b\": 2, \"a\": 1}"),
        [true, false, false]
    );
    assert_eq!(says("Lyon", "Paris"), [false, false, false]);
    assert!(expected_rules("  ", "anything").is_empty());
}

#[test]
fn an_impossible_client_baseline_is_refused() {
    let ok = RuleBaseline {
        rule: "check:kind".into(),
        kappa: 0.8,
        judge_kappa: 0.79,
        lo: Some(-0.1),
        hi: Some(0.1),
        n: 40,
    };
    assert_eq!(ok.refusal(40), None);
    for bad in [
        RuleBaseline {
            n: 41,
            ..ok.clone()
        },
        RuleBaseline {
            kappa: 1.2,
            ..ok.clone()
        },
        RuleBaseline {
            judge_kappa: f64::NAN,
            ..ok.clone()
        },
        RuleBaseline {
            hi: None,
            ..ok.clone()
        },
        RuleBaseline {
            lo: Some(0.3),
            ..ok.clone()
        },
        RuleBaseline {
            rule: " ".into(),
            ..ok.clone()
        },
    ] {
        assert!(bad.refusal(40).is_some(), "{bad:?}");
    }
}

/// A label session labels half its queue from the cells the judge failed. Weighted back to the
/// population, the sample's two kappas are the whole recording's.
#[test]
fn a_sample_drawn_by_the_judges_verdict_is_weighted_back_to_the_population() {
    let all = lab_rows(LAB2.0, LAB2.1, run_judge);
    let whole = best_rule_baseline(&all, None).expect("whole");
    let passed = all.iter().filter(|r| r.judge_pass).count() as u32;
    let strata = Strata {
        judge_pass: passed,
        judge_fail: all.len() as u32 - passed,
    };
    // Every judged failure, and every third pass: failures are three times over-represented.
    let mut seen = 0;
    let sample: Vec<BaselineRow> = all
        .into_iter()
        .filter(|r| {
            seen += u32::from(r.judge_pass);
            !r.judge_pass || seen % 3 == 0
        })
        .collect();
    let plain = best_rule_baseline(&sample, None).expect("plain");
    let weighted = best_rule_baseline(&sample, Some(&strata)).expect("weighted");
    let off = |b: &RuleBaseline| {
        (b.kappa - whole.kappa)
            .abs()
            .max((b.judge_kappa - whole.judge_kappa).abs())
    };
    assert!(off(&weighted) < 0.08, "{weighted:?} against {whole:?}");
    assert!(off(&weighted) < off(&plain), "{weighted:?} / {plain:?}");
    assert_eq!(
        weighted.n,
        sample.len() as u32,
        "n counts labels, not weights"
    );
}
