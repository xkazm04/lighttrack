//! Folding sampled judge results and deterministic scores into one case verdict.

use std::collections::HashMap;

use lighttrack_core::Rubric;

use super::screen;
use super::spend::{FailKind, Failed, Spend};
use super::{weighted, SampleDims};
use crate::parse::Parsed;
use crate::scorers::DetScore;
use crate::{Determinism, DimScore, EngineError, RubricOutcome};

/// Fold per-sample [`Parsed`] results (in index order) plus the deterministic dimensions `det` into
/// per-dimension means, the weighted overall, the floor-gated pass/fail, cross-sample agreement, and
/// honest cost/latency/failure accounting.
///
/// **Agreement covers the LLM dimensions only.** A deterministic dimension is scored once and is
/// exactly reproducible, so folding it in would drag every rubric's agreement toward 1.0 and hide the
/// judge's real disagreement. `overalls` are therefore the per-sample weighted means over the sampled
/// (LLM) dimensions, while the outcome's `overall` is the full weighted mean over every dimension.
pub(super) fn aggregate(
    results: &[Parsed<SampleDims>],
    rubric: &Rubric,
    model: &str,
    k: u32,
    det: &[DetScore],
    screened: Option<&str>,
) -> Result<RubricOutcome, Failed> {
    let mut per_dim: HashMap<String, Vec<f64>> = HashMap::new();
    // Samples that answered an `allow_na` dimension "not applicable", per dimension.
    let mut na: HashMap<String, u32> = HashMap::new();
    // Every sample's reasoning, in index order — not just the first. Samples 2..k were billed; their
    // justification is the audit trail for the mean they moved.
    let mut reasonings: HashMap<String, Vec<String>> = HashMap::new();
    let mut overalls: Vec<f64> = Vec::new();
    let (mut total_cost, mut any_cost, mut max_latency, mut in_tok, mut out_tok) =
        (0.0_f64, false, 0_u64, 0_u64, 0_u64);
    // With no LLM dimension no model ran, so claiming one scored the case would be a lie.
    let mut model_used = if k == 0 {
        "deterministic".into()
    } else {
        model.to_string()
    };
    let (mut parse_failures, mut parsed) = (0_u32, 0_u32);
    let mut first_raw_failure: Option<String> = None;

    for r in results {
        // Account cost/latency/tokens even for a dropped sample — the call still burned real tokens
        // and $, so hiding it would under-report the judge's true expense.
        if let Some(c) = r.cost_usd {
            total_cost += c;
            any_cost = true;
        }
        max_latency = max_latency.max(r.latency_ms);
        in_tok += r.input_tokens;
        out_tok += r.output_tokens;
        if !r.model.is_empty() {
            model_used = r.model.clone();
        }
        match &r.value {
            Some(dims) => {
                parsed += 1;
                let mut sample: Vec<(String, f64)> = Vec::with_capacity(dims.len());
                for (key, score, reasoning) in dims {
                    if !reasoning.is_empty() {
                        reasonings
                            .entry(key.clone())
                            .or_default()
                            .push(reasoning.clone());
                    }
                    // An N/A answer leaves this sample's overall too, so its weights renormalise
                    // exactly as the case's will.
                    match score {
                        Some(x) => {
                            per_dim.entry(key.clone()).or_default().push(*x);
                            sample.push((key.clone(), *x));
                        }
                        None => *na.entry(key.clone()).or_default() += 1,
                    }
                }
                // A sample that scored no dimension (a grounding-only rubric whose output yielded
                // zero claims) has no overall to disagree about.
                if !sample.is_empty() {
                    overalls.push(weighted(&sample, rubric));
                }
            }
            None => {
                parse_failures += 1;
                if first_raw_failure.is_none() {
                    first_raw_failure = r.raw_failure.clone();
                }
            }
        }
    }

    // Everything below that refuses a verdict still owes the spend of the calls already made.
    let spend = Spend {
        cost_usd: any_cost.then_some(total_cost),
        input_tokens: in_tok,
        output_tokens: out_tok,
    };

    // No sample parsed (even after repair): there is no real score to report. Surface the raw output
    // instead of recording a confident-looking 0.0 fail. (`k == 0` is the all-deterministic rubric,
    // which asked for no samples and is scored entirely from `det`.)
    if k > 0 && parsed == 0 {
        return Err(Failed::new(
            EngineError::Parse(
                first_raw_failure
                    .map(|raw| format!("no parseable rubric judge sample; last raw output: {raw}"))
                    .unwrap_or_else(|| "rubric judge produced no parseable samples".to_string()),
            ),
            FailKind::Unparseable,
            spend,
        ));
    }

    let dimensions: Vec<DimScore> = rubric
        .dimensions
        .iter()
        .map(|d| {
            // A deterministic dimension carries its own single verdict + reason; an LLM dimension is
            // the mean over the samples that parsed. Both land in the same weighting/floor math.
            let local = det.iter().find(|s| s.key == d.key);
            let v = per_dim.get(&d.key).cloned().unwrap_or_default();
            // A voided dimension (an `exec` whose sandbox was unavailable) reports 0.0 as a
            // placeholder and is excluded from the math below by `voided`, never by its score.
            // A model-judged dimension of a screened case was never asked: skipped, not scored.
            let skipped = screened.is_some() && local.is_none() && !d.kind.is_mechanical();
            // N/A only when no parsed sample scored it: one sample that found something to judge
            // outweighs any number that did not, and the dimension is the mean of those that did.
            let not_applicable =
                !skipped && local.is_none() && v.is_empty() && na.contains_key(&d.key);
            let (mean, voided) = match local {
                _ if skipped || not_applicable => (0.0, true),
                Some(s) => match s.score {
                    Some(x) => (x, false),
                    None => (0.0, true),
                },
                // A grounding dimension no sample scored: every parsed cut yielded zero claims.
                None if v.is_empty() => (0.0, d.kind.is_grounding()),
                None => (v.iter().sum::<f64>() / v.len() as f64, false),
            };
            DimScore {
                key: d.key.clone(),
                score: mean,
                reasonings: match local {
                    _ if skipped => vec![screen::skipped_reason(screened.unwrap_or_default())],
                    Some(s) => vec![s.reasoning.clone()],
                    None => reasonings.get(&d.key).cloned().unwrap_or_default(),
                },
                weight: d.weight,
                floor: d.floor,
                // A measurement that did not happen cannot breach a floor.
                floor_hit: !voided && d.floor.is_some_and(|f| mean < f),
                voided,
                skipped,
                not_applicable,
                grounding: None,
            }
        })
        .collect();

    // Every dimension voided means the sandbox was down for this case, not that the candidate was
    // bad. There is no verdict to report, and reporting 0.0/fail would be a confident-looking lie —
    // the same refusal as the no-parseable-sample path above.
    if !dimensions.is_empty() && dimensions.iter().all(|d| d.voided) {
        let why: Vec<String> = dimensions
            .iter()
            .zip(&rubric.dimensions)
            .map(
                |(d, spec)| match (d.not_applicable, spec.kind.is_grounding()) {
                    (true, _) => format!("'{}': not applicable", d.key),
                    (_, true) => format!("'{}': the output yielded zero claims", d.key),
                    _ => format!("'{}': the sandbox was unavailable", d.key),
                },
            )
            .collect();
        return Err(Failed::new(
            EngineError::Other(format!(
                "every rubric dimension was voided, so this case has no verdict ({})",
                why.join("; ")
            )),
            FailKind::Unverified,
            spend,
        ));
    }

    // A gating dimension whose measurement never ran cannot let the case pass: the floor is the
    // rubric's statement that this dimension decides the verdict, and "unavailable" is not "above
    // it". The case is unverified rather than failed — nothing showed the candidate was bad. A
    // zero-claim grounding dimension keeps its documented exclusion: no claims is a fact about the
    // output, not a measurement that failed to happen.
    let unmeasured: Vec<String> = dimensions
        .iter()
        .zip(&rubric.dimensions)
        .filter(|(d, spec)| {
            d.voided && !d.skipped && d.floor.is_some() && !spec.kind.is_grounding()
        })
        .map(|(d, _)| {
            let why = if d.not_applicable {
                "not applicable"
            } else {
                "unavailable"
            };
            format!(
                "'{}' (floor {:.2}, {why})",
                d.key,
                d.floor.unwrap_or_default()
            )
        })
        .collect();
    // An N/A answer on a floored dimension lands here too (the API refuses `allow_na` with a floor;
    // a rubric file can still carry both): a floor that may not apply decides nothing.
    if !unmeasured.is_empty() {
        return Err(Failed::new(
            EngineError::Other(format!(
                "gating dimension {} was voided, so this case has no verdict",
                unmeasured.join(", ")
            )),
            FailKind::Unverified,
            spend,
        ));
    }

    let overall = {
        // Voided dimensions leave the denominator as well as the numerator, so the dimensions that
        // *were* measured keep their relative weights instead of being quietly re-based.
        let den: f64 = dimensions
            .iter()
            .filter(|d| !d.voided)
            .map(|d| d.weight)
            .sum();
        if den > 0.0 {
            dimensions
                .iter()
                .filter(|d| !d.voided)
                .map(|d| d.score * d.weight)
                .sum::<f64>()
                / den
        } else {
            0.0
        }
    };
    // Identical gating to before, now read off the per-dimension `floor_hit` the outcome carries.
    let pass = overall >= rubric.threshold && dimensions.iter().all(|d| !d.floor_hit);
    // Agreement is measured over the samples that actually scored, not the requested count — a lone
    // surviving sample has nothing to disagree with, so it reports full agreement. An
    // all-deterministic rubric took no samples at all and is, by construction, in full agreement.
    let agreement = if overalls.len() > 1 {
        let max = overalls.iter().cloned().fold(f64::MIN, f64::max);
        let min = overalls.iter().cloned().fold(f64::MAX, f64::min);
        (1.0 - (max - min)).clamp(0.0, 1.0)
    } else {
        1.0
    };

    Ok(RubricOutcome {
        // Judged alone unless a batched caller stamps its size afterwards — aggregate itself is
        // batch-agnostic on purpose, so no verdict is scored by different code for having shared a call.
        batch_size: None,
        screened: screened.map(str::to_string),
        dimensions,
        overall,
        pass,
        cost_usd: if any_cost { Some(total_cost) } else { None },
        latency_ms: Some(max_latency),
        tokens: Some(in_tok + out_tok),
        input_tokens: Some(in_tok),
        output_tokens: Some(out_tok),
        model: model_used,
        samples: k,
        samples_parsed: parsed,
        agreement,
        parse_failures,
        // Both set by judge_with, which owns the prompt's fence signal and the per-sample stamps.
        injection_suspected: false,
        determinism: Determinism::BestEffort,
    })
}
