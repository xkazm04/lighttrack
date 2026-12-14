//! Judging one calibration item: the structured rubric (if any) or freeform criteria text, through
//! the same engine entries the benchmark uses, so κ describes the prompt production sends.

use anyhow::{Context, Result};

use lighttrack_core::{CalibrationItem, ModelPriceRow, Rubric};
use lighttrack_engine::{
    build_freeform_prompt, run_freeform_judge, run_rubric_judge, EngineConfig, FreeformContract,
};

use crate::util::price_gen_cost;

/// One judge call's result for one item.
#[derive(Debug, Clone)]
pub(crate) struct Judged {
    /// Normalized 0..1 overall score.
    pub(crate) overall: f64,
    /// Judge cost, priced from the book when the provider gives no $.
    pub(crate) cost: f64,
    /// Rubric mode: each dimension's score in rubric order; `None` = voided this run.
    pub(crate) dims: Vec<(String, Option<f64>)>,
    /// The judge's prose, when it gave any.
    pub(crate) reasoning: Option<String>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn judge_item(
    engine: &EngineConfig,
    jp: &str,
    jm: &str,
    rubric: &Option<Rubric>,
    rubric_text: Option<&str>,
    it: &CalibrationItem,
    samples: u32,
    prices: &[ModelPriceRow],
) -> Result<Judged> {
    if let Some(r) = rubric {
        // jobs=1: the item loop is already parallelized, so keep per-item sample judging sequential to
        // bound total concurrency at --jobs.
        let o = run_rubric_judge(
            engine,
            jp,
            jm,
            r,
            &it.input,
            it.expected.as_deref(),
            &it.output,
            samples,
            1,
        )
        .context("rubric judge failed")?;
        let cost = o
            .cost_usd
            .unwrap_or_else(|| price_gen_cost(prices, jp, jm, o.input_tokens, o.output_tokens));
        let reasoning: Vec<String> = o
            .dimensions
            .iter()
            .filter(|d| !d.reasoning().is_empty())
            .map(|d| format!("{}: {}", d.key, d.reasoning()))
            .collect();
        Ok(Judged {
            overall: o.overall,
            cost,
            dims: o
                .dimensions
                .iter()
                .map(|d| (d.key.clone(), (!d.voided).then_some(d.score)))
                .collect(),
            reasoning: (!reasoning.is_empty()).then(|| reasoning.join("\n")),
        })
    } else {
        // **One instrument.** This arm used to judge through `build_judge_prompt`, whose signature
        // had no `expected` parameter at all — while the benchmark judged the same criteria text
        // through `build_eval_prompt` *with* a fenced reference block. So the kappa that mints the
        // trust verdict (and that `judges::policy_block` lets gate a deploy) was measured on a
        // prompt production never sends. The item's reference answer goes in, exactly as the
        // benchmark sends it.
        let contract = FreeformContract::new(rubric_text.unwrap_or(""));
        let prompt = item_prompt(&contract, it);
        let v = run_freeform_judge(engine, jp, jm, &contract, &prompt, samples, 1)
            .context("judge failed")?;
        let cost = v
            .cost_usd
            .unwrap_or_else(|| price_gen_cost(prices, jp, jm, v.input_tokens, v.output_tokens));
        Ok(Judged {
            overall: v.overall,
            cost,
            dims: Vec::new(),
            reasoning: (!v.verdict.reasoning.is_empty()).then(|| v.verdict.reasoning.clone()),
        })
    }
}

/// The judging prompt for one calibration item: the **benchmark's** builder, with the item's
/// reference answer when it carries one. Extracted so the prompt calibration measures κ on is
/// assertable without a provider call — the whole point being that it is the same prompt production
/// sends, which it was not before.
fn item_prompt(contract: &FreeformContract, it: &CalibrationItem) -> lighttrack_engine::Prompt {
    build_freeform_prompt(contract, &it.input, it.expected.as_deref(), &it.output)
}

#[cfg(test)]
mod tests {
    use super::item_prompt;
    use lighttrack_core::{CalibrationItem, Rubric};
    use lighttrack_engine::FreeformContract;

    /// **The paraphrased rubric, measured by a fourth paraphrase.** Calibration used to judge
    /// through `build_judge_prompt`, whose signature had no `expected` at all, while the benchmark
    /// judged the same criteria with a fenced reference block — so the κ that mints the trust
    /// verdict described a prompt production never sent. One builder now, reference and all.
    #[test]
    fn calibration_judges_the_prompt_the_benchmark_sends() {
        let c = FreeformContract::new("be factually accurate");
        let with_ref = CalibrationItem {
            input: "what is the capital of France?".into(),
            output: "Paris".into(),
            context: None,
            expected: Some("Paris".into()),
            human_score: 1.0,
            note: None,
        };
        let p = item_prompt(&c, &with_ref);
        assert!(
            p.text.contains("REFERENCE / EXPECTED ANSWER"),
            "the item's reference answer never reached the judge"
        );
        assert!(p.text.contains("and the reference answer"));
        // Byte-identical to what the benchmark arm builds for the same case.
        let bench_shaped = lighttrack_engine::build_freeform_prompt(
            &c,
            &with_ref.input,
            with_ref.expected.as_deref(),
            &with_ref.output,
        );
        assert_eq!(
            strip_fence(&p.text),
            strip_fence(&bench_shaped.text),
            "calibration and the benchmark must judge through one prompt"
        );

        // An item with no reference gets no reference block — the honest shape, not an empty fence.
        let no_ref = CalibrationItem {
            expected: None,
            ..with_ref.clone()
        };
        assert!(!item_prompt(&c, &no_ref)
            .text
            .contains("REFERENCE / EXPECTED ANSWER"));

        // A rubric carrying domain context. The rubric arm judges through `run_rubric_judge`, as the
        // benchmark does, and that entry's one prompt builder is `build_rubric_prompt` - so whatever
        // the builder renders for `context`, calibration and the benchmark render the same.
        let rubric: Rubric = serde_json::from_value(serde_json::json!({
            "name": "triage",
            "context": "sig-node owns the kubelet; sig-network owns kube-proxy.",
            "dimensions": [{"key": "routing", "description": "routed to the owning SIG"}]
        }))
        .unwrap();
        assert!(rubric.context.is_some());
        let calib = lighttrack_engine::build_rubric_prompt(
            &rubric,
            &with_ref.input,
            with_ref.expected.as_deref(),
            &with_ref.output,
        );
        let bench = lighttrack_engine::build_rubric_prompt(
            &rubric,
            "what is the capital of France?",
            Some("Paris"),
            "Paris",
        );
        assert_eq!(strip_fence(&calib.text), strip_fence(&bench.text));
        assert!(calib.text.contains("REFERENCE / EXPECTED"));
        assert!(
            calib.text.contains("sig-node owns the kubelet"),
            "the rubric's context never reached the calibration judge"
        );
    }

    /// The fence mints a per-call nonce, so two builds of the same prompt differ only in their
    /// delimiter lines.
    fn strip_fence(text: &str) -> String {
        text.lines()
            .filter(|l| !l.contains("<<<LT:"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}
