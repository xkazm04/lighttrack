//! A case that errors still carries what its calls cost: the rubric, freeform and pairwise paths.
//! Every call here is billed 0.01 / 3 in / 2 out, so a spend is `0.01 × calls`.

use super::*;
use crate::judge::freeform::{freeform_accounted, FreeformContract};
use crate::pairwise::pairwise_via;
use crate::{FailKind, Spend};

const PER_CALL: f64 = 0.01;

fn billed(output: &str) -> GenOutcome {
    GenOutcome {
        attempts: 1,
        cost_usd: Some(PER_CALL),
        input_tokens: Some(3),
        output_tokens: Some(2),
        ..gen_outcome(output.to_string())
    }
}

/// Answers `outputs[index % len]` for every call, repair re-asks included; a sample listed in
/// `dead` fails hard (a transport/auth error) on its *first* call.
struct Billed {
    outputs: Vec<&'static str>,
    dead: Vec<usize>,
}

impl Generator for Billed {
    fn generate(&self, index: usize, _prompt: &str) -> Result<GenOutcome> {
        if self.dead.contains(&index) {
            return Err(EngineError::Auth {
                who: "fake".into(),
                status: 401,
            });
        }
        Ok(billed(self.outputs[index % self.outputs.len()]))
    }
}

fn spent_calls(s: &Spend, calls: u64) {
    assert!(
        (s.cost_usd.expect("a billed call reports its cost") - PER_CALL * calls as f64).abs()
            < 1e-9,
        "{calls} billed call(s), got {s:?}"
    );
    assert_eq!((s.input_tokens, s.output_tokens), (3 * calls, 2 * calls));
}

fn one_dim() -> Rubric {
    rubric(serde_json::json!({
        "name": "t", "threshold": 0.5,
        "dimensions": [{ "key": "quality", "description": "", "weight": 1.0 }]
    }))
}

/// Two samples, each unparseable and unparseable again after its repair: four billed calls, no
/// verdict. The error used to carry none of it.
#[test]
fn a_rubric_case_with_no_parseable_sample_keeps_what_its_calls_cost() {
    let r = one_dim();
    let gen = Billed {
        outputs: vec!["no json at all"],
        dead: vec![],
    };
    let err = judge_grounded_with(&gen, &r, &Prompt::plain("p"), "m", 2, 1, &[], None)
        .expect_err("nothing parsed");
    assert_eq!(err.kind, FailKind::Unparseable);
    spent_calls(&err.spend, 4);
}

/// One sample finishes, a sibling dies hard: the case errors, and the finished sample's calls are
/// still on the bill.
#[test]
fn a_rubric_case_that_dies_mid_way_keeps_the_samples_that_finished() {
    let r = one_dim();
    let gen = Billed {
        outputs: vec![r#"{"quality":{"score":0.9,"reasoning":"ok"}}"#],
        dead: vec![1],
    };
    let err = judge_grounded_with(&gen, &r, &Prompt::plain("p"), "m", 2, 1, &[], None)
        .expect_err("a dead call fails the case");
    assert_eq!(err.kind, FailKind::Call, "not blamed on the judge's output");
    spent_calls(&err.spend, 1);
}

#[test]
fn a_freeform_case_with_no_parseable_sample_keeps_what_its_calls_cost() {
    let gen = Billed {
        outputs: vec!["prose, no verdict"],
        dead: vec![],
    };
    let err = freeform_accounted(
        &gen,
        &FreeformContract::with_threshold("be exact", 0.5),
        &Prompt::plain("p"),
        "m",
        1,
        1,
    )
    .expect_err("nothing parsed");
    assert_eq!(err.kind, FailKind::Unparseable);
    spent_calls(&err.spend, 2);
}

/// Order 1 never produces a verdict (two calls: ask + repair); order 2 is fine (one call). The pair
/// fails, but both orders were billed — the good one's cost is not discarded with the bad one's.
#[test]
fn a_pairwise_game_where_one_order_fails_keeps_both_orders_spend() {
    let gen = |order: usize, _p: &str| -> Result<GenOutcome> {
        Ok(billed(if order == 0 {
            "rambling, no verdict"
        } else {
            r#"{"winner":"A","reasoning":"fine"}"#
        }))
    };
    let err = pairwise_via(gen, "q", None, "a", "b", None).expect_err("order 1 has no verdict");
    assert_eq!(err.kind, FailKind::Unparseable);
    spent_calls(&err.spend, 3);

    // Order 2 dying hard after order 1 succeeded keeps order 1's spend too.
    let gen = |order: usize, _p: &str| -> Result<GenOutcome> {
        if order == 1 {
            return Err(EngineError::Auth {
                who: "fake".into(),
                status: 401,
            });
        }
        Ok(billed(r#"{"winner":"A","reasoning":"fine"}"#))
    };
    let err = pairwise_via(gen, "q", None, "a", "b", None).expect_err("order 2 died");
    assert_eq!(err.kind, FailKind::Call);
    spent_calls(&err.spend, 1);
}
