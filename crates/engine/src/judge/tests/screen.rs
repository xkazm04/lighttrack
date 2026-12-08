//! Screening: a deterministic floor breach decides the case before any model is paid. Single and
//! batched paths, the skipped state, the overall of a screened case, and a measurement on the corpus.

use std::sync::Mutex;

use super::*;
use crate::judge::batch::{batch_with, BatchCase};

/// Records every prompt it is sent; answers one fixed verdict. `calls` is the whole bill.
struct Recording {
    reply: String,
    prompts: Mutex<Vec<String>>,
}

impl Recording {
    fn new(reply: &str) -> Self {
        Recording {
            reply: reply.into(),
            prompts: Mutex::new(Vec::new()),
        }
    }
    fn calls(&self) -> usize {
        self.prompts.lock().expect("lock").len()
    }
}

impl Generator for Recording {
    fn generate(&self, _index: usize, prompt: &str) -> Result<GenOutcome> {
        self.prompts.lock().expect("lock").push(prompt.to_string());
        Ok(gen_outcome(self.reply.clone()))
    }
}

/// An `exact` gate (floor 1.0, weight 2) beside an LLM dimension (weight 1).
fn gated() -> Rubric {
    rubric(serde_json::json!({
        "name": "gated", "threshold": 0.5,
        "dimensions": [
            { "key": "answer", "description": "", "weight": 2.0, "floor": 1.0, "kind": "exact" },
            { "key": "style", "description": "reads well", "weight": 1.0 }
        ]
    }))
}

fn judged(
    r: &Rubric,
    gen: &Recording,
    expected: &str,
    output: &str,
    samples: u32,
) -> Result<RubricOutcome> {
    let det = crate::scorers::evaluate_all(r, Some(expected), output, None)?;
    let prompt = build_rubric_prompt(r, "q", Some(expected), output);
    judge_with(gen, r, &prompt, "fake-model", samples, 1, &det)
}

#[test]
fn a_breached_deterministic_floor_makes_no_judge_call() {
    let gen = Recording::new(r#"{"style":{"score":1.0,"reasoning":"lovely"}}"#);
    let out = judged(&gated(), &gen, "Paris", "Berlin", 3).expect("a screened case is a verdict");

    assert_eq!(
        gen.calls(),
        0,
        "the case was failed before the judge was asked"
    );
    assert_eq!(
        out.screened.as_deref(),
        Some("answer"),
        "the breached floor is named"
    );
    assert!(!out.pass, "a screened case is a fail");
    assert_eq!(
        (out.samples, out.model.as_str()),
        (0, "deterministic"),
        "no model scored it, and it does not claim one did"
    );
    assert_eq!(out.cost_usd, None);

    let style = out
        .dimensions
        .iter()
        .find(|d| d.key == "style")
        .expect("style");
    assert!(style.skipped && style.voided, "a distinct, visible state");
    assert_eq!(
        style.score, 0.0,
        "a placeholder: never read it before `skipped`"
    );
    assert!(!style.floor_hit);
    assert!(
        style.reasoning().contains("answer"),
        "{}",
        style.reasoning()
    );

    let answer = out
        .dimensions
        .iter()
        .find(|d| d.key == "answer")
        .expect("answer");
    assert!(answer.floor_hit && !answer.skipped);
    assert_eq!(
        out.overall, 0.0,
        "the overall is the deterministic dimensions only (the gate scored 0.0), not a blend with a \
         style score nobody asked for"
    );
}

/// The other side of the rule: a floor that holds screens nothing, and the verdict is the one the
/// model-judged path always produced.
#[test]
fn a_held_floor_is_judged_as_before() {
    let gen = Recording::new(r#"{"style":{"score":0.5,"reasoning":"ok"}}"#);
    let out = judged(&gated(), &gen, "Paris", "Paris", 2).expect("judged");
    assert_eq!(gen.calls(), 2);
    assert!(out.screened.is_none());
    assert!(out.dimensions.iter().all(|d| !d.skipped));
    assert!((out.overall - (2.0 * 1.0 + 0.5) / 3.0).abs() < 1e-9);
}

/// A rubric with nothing model-judged has nothing to skip, so it is not "screened" even on a fail.
#[test]
fn an_all_deterministic_rubric_is_never_marked_screened() {
    let r = rubric(serde_json::json!({
        "name": "d", "threshold": 0.5,
        "dimensions": [{ "key": "answer", "description": "", "weight": 1.0, "floor": 1.0, "kind": "exact" }]
    }));
    let gen = Recording::new("{}");
    let out = judged(&r, &gen, "Paris", "Berlin", 1).expect("scored");
    assert!(out.screened.is_none() && !out.pass);
}

/// A batched case that is screened is removed from the batch: its text never reaches the model, the
/// survivors share the call, and the screened case still gets its (failing) verdict.
#[test]
fn a_screened_case_is_removed_from_the_batch_not_judged_and_discarded() {
    let r = gated();
    let cases = [
        BatchCase {
            input: "q",
            expected: Some("Paris"),
            output: "Paris",
        },
        BatchCase {
            input: "q",
            expected: Some("Paris"),
            output: "SCREENED-OUT-MARKER",
        },
        BatchCase {
            input: "q",
            expected: Some("Paris"),
            output: "Paris",
        },
    ];
    let reply = serde_json::json!({ "verdicts": [
        { "case_id": "case-0", "style": { "score": 0.8, "reasoning": "r" } },
        { "case_id": "case-2", "style": { "score": 0.6, "reasoning": "r" } },
    ]})
    .to_string();
    let gen = Recording::new(&reply);
    let out = batch_with(&gen, &r, &cases, "fake", 1, 1).expect("batch call");

    assert_eq!(gen.calls(), 1);
    assert!(
        !gen.prompts.lock().expect("lock")[0].contains("SCREENED-OUT-MARKER"),
        "a screened case must not be sent to the judge"
    );
    let screened = out[1].as_ref().expect("a verdict");
    assert_eq!(screened.screened.as_deref(), Some("answer"));
    assert!(!screened.pass && screened.batch_size.is_none());
    for i in [0, 2] {
        let o = out[i].as_ref().expect("judged");
        assert!(
            o.screened.is_none() && o.batch_size == Some(2),
            "shared with the live cases only"
        );
    }
    assert!((out[0].as_ref().unwrap().overall - (2.0 + 0.8) / 3.0).abs() < 1e-9);

    // Every case screened: no call at all.
    let all_bad = [BatchCase {
        input: "q",
        expected: Some("Paris"),
        output: "x",
    }];
    let gen = Recording::new(&reply);
    let out = batch_with(&gen, &r, &all_bad, "fake", 2, 1).expect("batch");
    assert_eq!(gen.calls(), 0);
    assert!(out[0].as_ref().expect("verdict").screened.is_some());
}

/// MEASUREMENT, not an assertion of a number: how many corpus cases a deterministic floor would
/// screen, and how many judge samples (one call each at minimum) that spares. Printed with
/// `--nocapture`; what is asserted is only that a screened case is a fail that made no call.
#[test]
fn corpus_screening_measurement() {
    use super::corpus::{cases as corpus_cases, run as corpus_run};
    let (mut screened, mut samples_skipped, mut total_samples) = (0u32, 0u64, 0u64);
    let all = corpus_cases();
    for case in &all {
        total_samples += case["samples"].as_u64().unwrap_or(0);
        let (out, _) = corpus_run(case);
        if out.screened.is_some() {
            screened += 1;
            samples_skipped += case["samples"].as_u64().unwrap_or(0);
            assert!(!out.pass && out.samples == 0);
        }
    }
    eprintln!(
        "corpus screening: {screened}/{} case(s) screened; {samples_skipped} of {total_samples} \
         recorded judge sample(s) would not be requested",
        all.len()
    );
}
