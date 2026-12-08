use serde_json::{json, Value};

use lighttrack_core::{Difficulty, Effort};

use super::claim::best_claim;
use crate::stats::{
    annotate_discrimination, annotate_effort_curve, annotate_frontier, CaseScore, CaseSpend,
    FrontierInput, FrontierRow, LadderRow,
};

/// Per-case scores over cases 1..n — a target that judged every case.
fn seq(scores: &[f64]) -> Vec<CaseScore> {
    scores
        .iter()
        .enumerate()
        .map(|(i, s)| CaseScore::new(i as u32 + 1, *s))
        .collect()
}

/// Per-case scores over an explicit set of case ids — a target that errored on the rest.
fn at(cases: &[u32], scores: &[f64]) -> Vec<CaseScore> {
    cases
        .iter()
        .zip(scores)
        .map(|(c, s)| CaseScore::new(*c, *s))
        .collect()
}

fn target(label: &str, scores: Vec<CaseScore>) -> (String, f64, Vec<CaseScore>) {
    let mean = scores.iter().map(|c| c.score).sum::<f64>() / scores.len().max(1) as f64;
    (label.to_string(), mean, scores)
}

/// **THE HEADLINE.** Two targets that each errored on a *different* case and finished with
/// *equal counts*. Both score the case's difficulty exactly, so on every case they both judged
/// they are identical and there is nothing to separate.
///
/// Against the unfixed code this printed
/// `{"label":"a","mean":0.55,"mean_delta":0.15,"p_value":0.0,"significant":true,…}` — a
/// *certain* win (zero stderr, p exactly 0) built entirely out of the one-case offset, because
/// the guard checked `run.len() != baseline.len()` and the vectors were both length 5.
#[test]
fn two_targets_erroring_on_different_cases_are_never_paired_misaligned() {
    let d = [0.10, 0.25, 0.40, 0.55, 0.70, 0.85]; // a difficulty ladder
    let a = at(&[2, 3, 4, 5, 6], &d[1..6]); // errored case 1
    let b = at(&[1, 2, 3, 4, 5], &d[0..5]); // errored case 6
    assert_eq!(a.len(), b.len(), "the count check would have passed");
    let claim = best_claim(&[target("a", a), target("b", b)]);
    assert_eq!(
        claim["significant"],
        json!(false),
        "identical on every shared case — there is no gap to be significant: {claim}"
    );
    assert_eq!(claim["mean_delta"], json!(0.0), "{claim}");
    assert_eq!(
        claim["n_cases"],
        json!(4),
        "the claim's n is the intersection (cases 2..5), not either vector's length: {claim}"
    );
    assert_eq!(claim["cases_dropped"], json!(2), "{claim}");
    assert!(
        claim["caveats"][0]
            .as_str()
            .unwrap_or_default()
            .contains("judged by only one"),
        "the subset is disclosed on the claim: {claim}"
    );
    // The mean-based ranking is untouched — `a` is still the highest mean, it just cannot be
    // called a winner. This is the behaviour change stated out loud, not a hidden refusal.
    assert_eq!(claim["label"], json!("a"));
    assert_eq!(claim["runner_up"], json!("b"));
}

/// The other half, so the fix cannot be satisfied by never claiming anything: two targets over
/// the SAME cases with a real, consistent gap still get a tested `best`, with a clean n.
#[test]
fn a_real_gap_over_the_same_cases_is_still_a_tested_best() {
    let b = [0.60, 0.62, 0.61, 0.63, 0.60, 0.62];
    let a: Vec<f64> = b.iter().map(|x| x + 0.20).collect();
    let claim = best_claim(&[target("a", seq(&a)), target("b", seq(&b))]);
    assert_eq!(claim["significant"], json!(true), "{claim}");
    assert_eq!(claim["n_cases"], json!(6));
    assert_eq!(claim["cases_dropped"], json!(0));
    assert!(claim.get("caveats").is_none(), "nothing to caveat: {claim}");
}

/// Two targets that share no case at all cannot be tested, and the claim says which refusal it
/// is rather than reporting an untested argmax as a winner.
#[test]
fn two_targets_over_disjoint_cases_cannot_be_tested() {
    let claim = best_claim(&[
        target("a", at(&[1, 2, 3], &[0.9, 0.9, 0.9])),
        target("b", at(&[7, 8, 9], &[0.5, 0.5, 0.5])),
    ]);
    assert_eq!(claim["significant"], json!(false));
    assert_eq!(claim["n_cases"], json!(0), "no test ran: {claim}");
    assert!(
        claim["note"]
            .as_str()
            .unwrap_or_default()
            .contains("no case was judged in both"),
        "{claim}"
    );
}

/// The runner→render seam for the new keys, end to end. The frontier is computed in the runner
/// and *only* marked in the renderer, so a marker or a sentence that exists on one side of that
/// seam and not the other is worth nothing — and this is the seam the two crates' own unit tests
/// each mock away.
#[test]
fn the_frontier_and_recommendation_reach_the_rendered_leaderboard() {
    let cheap = vec![0.80, 0.71, 0.90, 0.61, 0.84, 0.75];
    let dear = vec![0.79, 0.72, 0.88, 0.63, 0.85, 0.77]; // marginally the higher mean
    let rows = [
        FrontierRow {
            label: "cheap".into(),
            mean: cheap.iter().sum::<f64>() / 6.0,
            gen_cost_usd: 0.006,
            judged_cases: 6,
            gen_unpriced: false,
            p50_ms: Some(100),
            p95_ms: Some(150),
            scores: seq(&cheap),
        },
        FrontierRow {
            label: "dear".into(),
            mean: dear.iter().sum::<f64>() / 6.0,
            gen_cost_usd: 0.240,
            judged_cases: 6,
            gen_unpriced: false,
            p50_ms: Some(400),
            p95_ms: Some(800),
            scores: seq(&dear),
        },
        // Cheapest and fastest of all, and 0.30 below on every case — so the run CAN separate
        // it, the walk steps past it, and the run does not read as one that separated nothing.
        FrontierRow {
            label: "awful".into(),
            mean: dear.iter().sum::<f64>() / 6.0 - 0.30,
            gen_cost_usd: 0.0036,
            judged_cases: 6,
            gen_unpriced: false,
            p50_ms: Some(50),
            p95_ms: Some(60),
            scores: seq(&dear.iter().map(|x| x - 0.30).collect::<Vec<_>>()),
        },
    ];
    let mut summary = json!({
        "n_cases": 6, "status": "no_baseline",
        "targets": [
            { "label": "cheap", "mean": 0.768, "errored": 0 },
            { "label": "dear", "mean": 0.773, "errored": 0 },
            { "label": "awful", "mean": 0.473, "errored": 0 },
        ],
    });
    annotate_frontier(
        &mut summary,
        &FrontierInput {
            rows: &rows,
            partial: false,
            partial_reason: "",
        },
    );
    assert_eq!(summary["recommendation"]["label"], json!("cheap"));
    let md = lighttrack_render::render("compare", &summary).unwrap_or_default();
    assert!(
        md.contains("Front"),
        "the marker column reaches the table: {md}"
    );
    assert!(
        md.contains("**Cheapest sufficient: cheap ($0.00100/case)**"),
        "the sentence reaches the reader, priced per case: {md}"
    );
    // …and the sentence is about a target that is NOT the highest mean, which is the whole
    // reason the feature exists.
    assert!(md.contains("Highest mean: dear"), "{md}");
}

/// A run that stopped early prints the table and refuses the recommendation, in the same breath.
#[test]
fn a_halted_run_renders_its_table_and_refuses_to_recommend() {
    let rows = [
        FrontierRow {
            label: "a".into(),
            mean: 0.8,
            gen_cost_usd: 0.006,
            judged_cases: 6,
            gen_unpriced: false,
            p50_ms: Some(100),
            p95_ms: Some(150),
            scores: seq(&[0.80, 0.71, 0.90, 0.61, 0.84, 0.75]),
        },
        FrontierRow {
            label: "b".into(),
            mean: 0.79,
            gen_cost_usd: 0.24,
            judged_cases: 6,
            gen_unpriced: false,
            p50_ms: Some(400),
            p95_ms: Some(800),
            scores: seq(&[0.79, 0.72, 0.88, 0.63, 0.85, 0.77]),
        },
    ];
    let mut summary = json!({
        "n_cases": 6, "budget_halted": true, "spend_usd": 1.0,
        "targets": [{ "label": "a", "mean": 0.8, "errored": 0 },
                    { "label": "b", "mean": 0.79, "errored": 0 }],
    });
    annotate_frontier(
        &mut summary,
        &FrontierInput {
            rows: &rows,
            partial: true,
            partial_reason: "halted at its spend ceiling",
        },
    );
    assert_eq!(summary["recommendation"]["label"], Value::Null);
    let md = lighttrack_render::render("compare", &summary).unwrap_or_default();
    assert!(md.contains("**PARTIAL"), "{md}");
    assert!(
        md.contains("No cheapest-sufficient recommendation")
            && md.contains("halted at its spend ceiling"),
        "the refusal names the stop condition: {md}"
    );
}

/// A summary of `n` bare leaderboard rows — enough for the render layer, which is all these two
/// tests need beside the tier block.
fn plain_summary(labels: &[&str]) -> Value {
    json!({
        "n_cases": 6, "status": "no_baseline",
        "targets": labels.iter().map(|l| json!({ "label": l, "mean": 0.9, "errored": 0 }))
            .collect::<Vec<_>>(),
    })
}

/// **THE LIVE RUN, through the whole seam.** Round 1 of the 2026-09-07 matrix: six targets, an
/// `easy` tier every one of them scored 1.00 on, a `hard` tier they differed on. 36 of that
/// run's 54 generation calls bought no information and the rendered table could not say so —
/// the difficulty reached the runner and no statistic ever read it.
///
/// The verdict is computed in the runner and only *printed* by the renderer, so a sentence that
/// exists on one side of that seam and not the other is worth nothing — and it is the seam each
/// crate's own unit tests mock away.
#[test]
fn the_tier_verdict_reaches_the_rendered_matrix_summary() {
    let tiers: Vec<Option<Difficulty>> = ["easy", "easy", "easy", "hard", "hard", "hard"]
        .iter()
        .map(|s| Difficulty::parse(s))
        .collect();
    let labels = [
        "haiku@low",
        "haiku@high",
        "sonnet@low",
        "sonnet@high",
        "opus@low",
        "opus@high",
    ];
    let hard = [
        [0.5, 0.5, 0.5],
        [1.0, 0.5, 0.5],
        [1.0, 1.0, 0.5],
        [1.0, 1.0, 1.0],
        [0.5, 1.0, 0.5],
        [0.5, 0.5, 1.0],
    ];
    let scored: Vec<(&str, Vec<CaseScore>)> = labels
        .iter()
        .zip(hard)
        .map(|(l, h)| {
            let mut s = vec![1.0, 1.0, 1.0];
            s.extend(h);
            (*l, seq(&s))
        })
        .collect();
    let mut summary = plain_summary(&labels);
    annotate_discrimination(
        &mut summary,
        &scored
            .iter()
            .map(|(l, s)| (*l, s.as_slice()))
            .collect::<Vec<_>>(),
        &tiers,
    );
    let md = lighttrack_render::render("compare", &summary).unwrap_or_default();
    assert!(
        md.contains(
            "**easy** (3 case(s), 6 target(s)): every target scored 1.00 (spread 0.00) \
                     — this tier separated no targets."
        ),
        "the sentence that would have saved two thirds of the run must reach the reader: {md}"
    );
    assert!(
        md.contains("**hard**") && md.contains("this tier separated targets"),
        "and the tier that DID discriminate must be named as such: {md}"
    );
    // Descriptive, not inferential: no significance vocabulary anywhere in the block.
    let block = md
        .split("Per-tier discrimination")
        .nth(1)
        .unwrap_or_default();
    for banned in ["p=", "α", "significant"] {
        assert!(
            !block.contains(banned),
            "'{banned}' dressed a descriptive verdict as a test: {block}"
        );
    }
}

/// **The compatibility gate at the seam.** A matrix whose cases carry no grades at all must
/// render the *bytes* it rendered before this existed — no block, no empty table, no zero-filled
/// ungraded row. Half the real corpora out there have no difficulty column.
#[test]
fn an_ungraded_matrix_renders_byte_identically() {
    let labels = ["a", "b"];
    let before = lighttrack_render::render("compare", &plain_summary(&labels)).unwrap_or_default();
    let scored: Vec<(&str, Vec<CaseScore>)> = labels
        .iter()
        .map(|l| (*l, seq(&[0.9, 0.8, 0.7, 0.6, 0.5, 0.4])))
        .collect();
    let mut summary = plain_summary(&labels);
    annotate_discrimination(
        &mut summary,
        &scored
            .iter()
            .map(|(l, s)| (*l, s.as_slice()))
            .collect::<Vec<_>>(),
        &[None; 6],
    );
    assert!(
        summary.get("tier_discrimination").is_none(),
        "an ungraded corpus earns no block: {summary}"
    );
    assert_eq!(
        lighttrack_render::render("compare", &summary).unwrap_or_default(),
        before,
        "an ungraded run must render exactly what it rendered before"
    );
    assert!(!before.is_empty() && !before.contains("Per-tier"));
}

/// **THE LIVE FINDING, through the whole seam.** The 2026-09-07 run measured sonnet's thinking
/// rising ~10× from `low` to `high` with correctness flat — by hand, afterwards, because nothing
/// in the framework recorded it. The verdict is computed in the runner and only *printed* by the
/// renderer, so a sentence that exists on one side of that seam and not the other is worth
/// nothing — and it is the seam each crate's own unit tests mock away.
#[test]
fn the_effort_curve_reaches_the_rendered_matrix_summary() {
    let spend = |case: u32, score: f64, tokens: f64| CaseSpend {
        case,
        score,
        pass: score >= 0.5,
        output_tokens: Some(tokens),
        reasoning_tokens: None,
        cost_usd: Some(0.001),
    };
    let low: Vec<CaseSpend> = (1..=4).map(|i| spend(i, 1.0, 360.0)).collect();
    let high: Vec<CaseSpend> = (1..=4).map(|i| spend(i, 1.0, 3472.0)).collect();
    let rows = [
        LadderRow {
            label: "anthropic/sonnet@low",
            key: "anthropic/sonnet|".into(),
            model: "anthropic/sonnet".into(),
            effort: Effort::Low,
            cases: &low,
        },
        LadderRow {
            label: "anthropic/sonnet@high",
            key: "anthropic/sonnet|".into(),
            model: "anthropic/sonnet".into(),
            effort: Effort::High,
            cases: &high,
        },
    ];
    let mut summary = plain_summary(&["anthropic/sonnet@low", "anthropic/sonnet@high"]);
    annotate_effort_curve(&mut summary, &rows, &[None; 4], 1);
    let md = lighttrack_render::render("compare", &summary).unwrap_or_default();
    assert!(
        md.contains("**anthropic/sonnet low→high** (4 shared case(s))"),
        "the step reaches the reader: {md}"
    );
    assert!(
        md.contains("thinking ×9.6 (median 360→3472 output tokens)"),
        "the number the live run had to measure by hand: {md}"
    );
    assert!(
        md.contains("nothing about the verdicts changed"),
        "a live dial that bought nothing is named: {md}"
    );
    assert!(
        md.contains("Caveat: one draw per case"),
        "a single-draw run discloses that a flip could be noise: {md}"
    );
    // Descriptive: the block must not borrow the vocabulary of the tested claims above it.
    let block = md.split("Effort curve").nth(1).unwrap_or_default();
    for banned in ["p=", "α", "significant"] {
        assert!(
            !block.contains(banned),
            "'{banned}' dressed a descriptive verdict as a test: {block}"
        );
    }
}

/// A matrix with no effort ladder renders exactly what it rendered before — the compatibility
/// half, which is what keeps this from being a cosmetic change to every existing table.
#[test]
fn a_matrix_without_an_effort_ladder_renders_byte_identically() {
    let before =
        lighttrack_render::render("compare", &plain_summary(&["a", "b"])).unwrap_or_default();
    let mut summary = plain_summary(&["a", "b"]);
    annotate_effort_curve(&mut summary, &[], &[None; 4], 3);
    assert!(summary.get("effort_curve").is_none(), "{summary}");
    assert_eq!(
        lighttrack_render::render("compare", &summary).unwrap_or_default(),
        before
    );
}
