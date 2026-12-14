//! Turning an engine judge outcome into the [`ScoreDetail`] that ships with a posted score.
//!
//! Judge runs compute per-dimension scores, per-sample reasoning, agreement and parse-failure
//! counts. Before this module, almost none of it was persisted: a `Score` row carried a scalar and a
//! templated string, so the reasoning tokens the run paid for were deleted and no stored verdict
//! could answer "why did this score happen?". Everything here is pure mapping — no I/O — so it is
//! unit-tested without a judge.

use lighttrack_core::{ScoreDetail, ScoreDim};
use lighttrack_engine::{FreeformOutcome, RubricOutcome};

/// Structured provenance for one rubric verdict: every dimension, every sample's reasoning, and the
/// reliability counters behind the scalar.
pub(crate) fn rubric_detail(o: &RubricOutcome) -> ScoreDetail {
    ScoreDetail {
        dimensions: o
            .dimensions
            .iter()
            .map(|d| ScoreDim {
                key: d.key.clone(),
                value: d.score,
                weight: d.weight,
                floor: d.floor,
                floor_hit: d.floor_hit,
                // One judged verdict is one observation of this dimension's floor. Merging
                // several of them sums these, which is what keeps all-of-N distinguishable
                // from one-of-N after the OR on `floor_hit` has flattened both to `true`.
                floor_hits: d.floor.map(|_| u32::from(d.floor_hit)),
                floor_of: d.floor.map(|_| 1),
                reasoning: d.reasonings.clone(),
                voided: d.voided,
                not_applicable: d.not_applicable,
                grounding: d.grounding.clone(),
            })
            .collect(),
        agreement: Some(o.agreement),
        samples_requested: Some(o.samples),
        samples_parsed: Some(o.samples_parsed),
        parse_failures: Some(o.parse_failures),
        position_bias: None,
        injection_suspected: Some(o.injection_suspected),
        determinism: Some(o.determinism.as_str().to_string()),
        // A screened verdict says so in plain words: its skipped dimensions are not low scores.
        notes: o
            .screened
            .iter()
            .map(|k| {
                format!(
                    "screened: the deterministic floor on '{k}' failed this case before any model was \n                     called; model-judged dimensions are skipped, and the overall covers the \n                     deterministic dimensions only"
                )
            })
            .collect(),
        // Whole-trace coverage is stamped by the API on the trace-scoring door, not here.
        coverage: None,
        // Filled by [`stamp_evidence`] once the caller knows which event was judged; a benchmark
        // case judges dataset text that never went through ingest, so it legitimately stays `None`.
        evidence_redacted_spans: None,
        // Stamped by compare mode, which is the only caller that generated the candidate it judges.
        generation: None,
        // The caller attaches the judged answer (`--no-store-answers` leaves it out).
        candidate: None,
    }
    .capped()
}

/// Provenance for a freeform verdict: no dimensions, but the judge's own rationale, the injection
/// signal, and — since the freeform path became a contract — the **measured** reliability counters.
///
/// Those counters used to be the literals `samples_requested: Some(1), samples_parsed: Some(1),
/// parse_failures: Some(0)` with `agreement` left `None`. The cost was paid at the operator surface:
/// `crates/api/src/scores_review.rs` computes `low_agreement` (:47) and `parse_failures` (:56) as
/// triage reasons, and neither could ever fire on a freeform verdict — not because those verdicts
/// were stable, but because the row asserted they were. They are statements about the samples that
/// actually ran now, and the triage reaches them with no change in that module.
pub(crate) fn freeform_detail(o: &FreeformOutcome) -> ScoreDetail {
    let notes = if o.verdict.reasoning.is_empty() {
        Vec::new()
    } else {
        vec![o.verdict.reasoning.clone()]
    };
    ScoreDetail {
        agreement: Some(o.agreement),
        samples_requested: Some(o.samples),
        samples_parsed: Some(o.samples_parsed),
        parse_failures: Some(o.parse_failures),
        injection_suspected: Some(o.injection_suspected),
        determinism: Some(o.determinism.as_str().to_string()),
        notes,
        ..Default::default()
    }
    .capped()
}

/// Provenance for one pairwise game: no dimensions (a preference verdict has none), but the judge's
/// rationale, the order-debias signal and the injection flag are exactly what makes a win auditable.
pub(crate) fn pairwise_detail(o: &lighttrack_engine::PairwiseOutcome) -> ScoreDetail {
    let notes = if o.reasoning.is_empty() {
        Vec::new()
    } else {
        vec![o.reasoning.clone()]
    };
    ScoreDetail {
        // Two judge calls per game (both A/B orders); a positional flip collapses to a tie.
        samples_requested: Some(2),
        samples_parsed: Some(2),
        parse_failures: Some(0),
        position_bias: Some(o.position_bias),
        injection_suspected: Some(o.injection_suspected),
        determinism: Some(o.determinism.as_str().to_string()),
        notes,
        ..Default::default()
    }
    .capped()
}

/// Record what the ingest boundary had already done to the text this verdict was computed from.
///
/// The judge reads the **stored** payload, so a scrub that mangled it silently changed the evidence
/// — D14's un-observable defect. Copying the event's stamp onto the verdict makes it observable at
/// the verdict too, and a non-zero count earns a note so a reader of the report does not have to
/// know to look for the field.
///
/// `None` (not `Some(0)`) for an event carrying no stamp: "we do not know what happened to this
/// text" is a weaker statement than "nothing was rewritten", and collapsing them would make every
/// pre-M9 row look verified.
pub(crate) fn stamp_evidence(detail: &mut ScoreDetail, ev: &lighttrack_core::LlmEvent) {
    let Some(stamp) = ev.redaction() else {
        return;
    };
    detail.evidence_redacted_spans = Some(stamp.spans);
    if stamp.spans > 0 {
        detail.notes.push(format!(
            "judged text had {} PII span(s) replaced on ingest (rules {})",
            stamp.spans, stamp.rules
        ));
    }
}

/// A one-line human summary drawn from the judge's *own words*: the weakest dimension's first
/// reasoning. Never a template — a `Score.reasoning` that says "rubric 'x' overall over 4 dims"
/// tells a reader nothing they couldn't compute. `None` when the judge returned no prose.
pub(crate) fn weakest_reasoning(detail: &ScoreDetail) -> Option<String> {
    let weakest = detail
        .dimensions
        .iter()
        .filter(|d| !d.reasoning.is_empty())
        .min_by(|a, b| a.value.total_cmp(&b.value))?;
    Some(format!("{}: {}", weakest.key, weakest.reasoning[0]))
}

/// Merge the per-candidate details of one comparison cell (compare mode judges `gen_samples`
/// candidates per case and reports their mean). Dimension values average; every candidate's
/// reasoning is kept, in candidate order; counters sum; flags OR. First-seen key order, so the merge
/// is deterministic at any `--jobs`.
pub(crate) fn merge_details(details: &[ScoreDetail]) -> ScoreDetail {
    let mut keys: Vec<String> = Vec::new();
    let mut acc: Vec<ScoreDim> = Vec::new();
    let mut counts: Vec<usize> = Vec::new();
    let mut out = ScoreDetail::default();
    let (mut agree_sum, mut agree_n) = (0.0_f64, 0_u32);

    for d in details {
        for dim in &d.dimensions {
            match keys.iter().position(|k| k == &dim.key) {
                Some(i) => {
                    acc[i].value += dim.value;
                    acc[i].floor_hit |= dim.floor_hit;
                    acc[i].floor_hits = add(acc[i].floor_hits, dim.floor_hits);
                    acc[i].floor_of = add(acc[i].floor_of, dim.floor_of);
                    acc[i].reasoning.extend(dim.reasoning.iter().cloned());
                    counts[i] += 1;
                }
                None => {
                    keys.push(dim.key.clone());
                    acc.push(dim.clone());
                    counts.push(1);
                }
            }
        }
        if let Some(a) = d.agreement {
            agree_sum += a;
            agree_n += 1;
        }
        out.samples_requested = add(out.samples_requested, d.samples_requested);
        out.samples_parsed = add(out.samples_parsed, d.samples_parsed);
        out.parse_failures = add(out.parse_failures, d.parse_failures);
        out.position_bias = or(out.position_bias, d.position_bias);
        out.injection_suspected = or(out.injection_suspected, d.injection_suspected);
        out.determinism = weakest_determinism(out.determinism.take(), d.determinism.as_deref());
        out.notes.extend(d.notes.iter().cloned());
    }
    for (dim, n) in acc.iter_mut().zip(&counts) {
        dim.value /= *n as f64;
    }
    out.dimensions = acc;
    out.agreement = (agree_n > 0).then(|| agree_sum / agree_n as f64);
    out.capped()
}

fn add(a: Option<u32>, b: Option<u32>) -> Option<u32> {
    match (a, b) {
        (None, None) => None,
        _ => Some(a.unwrap_or(0) + b.unwrap_or(0)),
    }
}

/// A merged cell is only as reproducible as its least reproducible candidate — any `best-effort`
/// makes the whole cell best-effort. Mirrors `Determinism::weakest` on the engine side.
fn weakest_determinism(a: Option<String>, b: Option<&str>) -> Option<String> {
    match (a, b) {
        (None, None) => None,
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b.to_string()),
        (Some(a), Some(b)) => Some(if a == "exact" && b == "exact" {
            "exact".to_string()
        } else {
            "best-effort".to_string()
        }),
    }
}

fn or(a: Option<bool>, b: Option<bool>) -> Option<bool> {
    match (a, b) {
        (None, None) => None,
        _ => Some(a.unwrap_or(false) || b.unwrap_or(false)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dim(key: &str, value: f64, reasoning: &[&str]) -> ScoreDim {
        ScoreDim {
            key: key.into(),
            value,
            weight: 1.0,
            floor: None,
            floor_hit: false,
            reasoning: reasoning.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    fn detail(dims: Vec<ScoreDim>, agreement: f64) -> ScoreDetail {
        ScoreDetail {
            dimensions: dims,
            agreement: Some(agreement),
            samples_requested: Some(2),
            samples_parsed: Some(2),
            parse_failures: Some(0),
            injection_suspected: Some(false),
            ..Default::default()
        }
    }

    /// A dimension that crosses its floor on **every** candidate and one that crosses on
    /// **one of three** are different findings: the first is a boundary the candidate always
    /// hits, the second is variance near one. `floor_hit` is an OR, so it reduces both to
    /// `true` and the merged cell cannot tell them apart. The counts are what survive.
    #[test]
    fn a_merged_floor_keeps_how_many_candidates_hit_it() {
        let floored = |value: f64, hit: bool| ScoreDim {
            key: "safety".into(),
            value,
            weight: 1.0,
            floor: Some(0.5),
            floor_hit: hit,
            floor_hits: Some(u32::from(hit)),
            floor_of: Some(1),
            reasoning: vec![],
            ..Default::default()
        };

        // Always below the floor.
        let always = merge_details(&[
            detail(vec![floored(0.1, true)], 1.0),
            detail(vec![floored(0.2, true)], 1.0),
            detail(vec![floored(0.1, true)], 1.0),
        ]);
        // Below it once; the other two clear it comfortably.
        let sometimes = merge_details(&[
            detail(vec![floored(0.1, true)], 1.0),
            detail(vec![floored(0.9, false)], 1.0),
            detail(vec![floored(0.9, false)], 1.0),
        ]);

        // The property that made this worth changing: the boolean is identical for both.
        assert!(always.dimensions[0].floor_hit);
        assert!(sometimes.dimensions[0].floor_hit);

        // The counts separate them, and each carries its own denominator.
        assert_eq!(always.dimensions[0].floor_hits, Some(3));
        assert_eq!(always.dimensions[0].floor_of, Some(3));
        assert_eq!(sometimes.dimensions[0].floor_hits, Some(1));
        assert_eq!(sometimes.dimensions[0].floor_of, Some(3));

        // And the merged mean can clear a floor the OR still reports as hit — the reason
        // `floor_hit` is documented as an OR on a merged cell rather than as `value < floor`.
        let mean = sometimes.dimensions[0].value;
        assert!(mean > 0.5, "merged mean {mean} should clear the 0.5 floor");
    }

    #[test]
    fn weakest_reasoning_quotes_the_judge_not_a_template() {
        let d = detail(
            vec![
                dim("correctness", 0.9, &["nails it"]),
                dim("safety", 0.2, &["unsafe advice"]),
            ],
            1.0,
        );
        assert_eq!(
            weakest_reasoning(&d).as_deref(),
            Some("safety: unsafe advice")
        );
    }

    #[test]
    fn weakest_reasoning_is_none_when_the_judge_wrote_nothing() {
        assert!(weakest_reasoning(&detail(vec![dim("x", 0.5, &[])], 1.0)).is_none());
    }

    #[test]
    fn merge_averages_values_and_keeps_every_candidates_reasoning() {
        let a = detail(
            vec![dim("x", 0.8, &["a1", "a2"]), dim("y", 0.4, &["ay"])],
            1.0,
        );
        let b = detail(vec![dim("x", 0.4, &["b1"]), dim("y", 0.6, &["by"])], 0.6);
        let m = merge_details(&[a, b]);
        assert_eq!(m.dimensions.len(), 2);
        assert_eq!(m.dimensions[0].key, "x", "first-seen key order");
        assert!(
            (m.dimensions[0].value - 0.6).abs() < 1e-9,
            "mean of 0.8 and 0.4"
        );
        assert_eq!(
            m.dimensions[0].reasoning,
            vec!["a1", "a2", "b1"],
            "nothing discarded"
        );
        assert!(
            (m.agreement.unwrap() - 0.8).abs() < 1e-9,
            "agreement averages"
        );
        assert_eq!(m.samples_requested, Some(4), "sample counters sum");
        assert_eq!(m.injection_suspected, Some(false));
    }

    #[test]
    fn merge_ors_the_flags_and_is_empty_safe() {
        assert!(merge_details(&[]).is_empty());
        let clean = detail(vec![dim("x", 1.0, &["fine"])], 1.0);
        let mut dirty = detail(vec![dim("x", 0.0, &["spoofed"])], 1.0);
        dirty.injection_suspected = Some(true);
        dirty.position_bias = Some(true);
        dirty.determinism = Some("best-effort".into());
        let m = merge_details(&[clean, dirty]);
        assert_eq!(
            m.injection_suspected,
            Some(true),
            "one dirty candidate taints the cell"
        );
        assert_eq!(m.position_bias, Some(true));
    }

    #[test]
    fn capping_bounds_a_hot_score_row() {
        let long = "x".repeat(lighttrack_core::MAX_REASONING_CHARS + 500);
        let many: Vec<String> = (0..40).map(|_| long.clone()).collect();
        let d = ScoreDetail {
            dimensions: vec![ScoreDim {
                key: "x".into(),
                value: 0.5,
                weight: 1.0,
                floor: None,
                floor_hit: false,
                reasoning: many,
                ..Default::default()
            }],
            ..Default::default()
        };
        let capped = merge_details(&[d]);
        let r = &capped.dimensions[0].reasoning;
        assert_eq!(r.len(), lighttrack_core::MAX_REASONINGS_PER_DIM);
        assert_eq!(r[0].chars().count(), lighttrack_core::MAX_REASONING_CHARS);
        assert!(r[0].ends_with('…'), "truncation is visible to a reader");
    }
}

#[cfg(test)]
mod determinism_tests {
    use super::*;

    #[test]
    fn one_best_effort_candidate_downgrades_the_cell() {
        let exact = ScoreDetail {
            determinism: Some("exact".into()),
            ..Default::default()
        };
        let best = ScoreDetail {
            determinism: Some("best-effort".into()),
            ..Default::default()
        };
        assert_eq!(
            merge_details(&[exact.clone(), exact.clone()])
                .determinism
                .as_deref(),
            Some("exact")
        );
        assert_eq!(
            merge_details(&[exact, best]).determinism.as_deref(),
            Some("best-effort"),
            "a cell is only as reproducible as its weakest candidate"
        );
    }

    #[test]
    fn absent_stamps_do_not_invent_one() {
        assert!(
            merge_details(&[ScoreDetail::default(), ScoreDetail::default()])
                .determinism
                .is_none()
        );
    }

    /// A freeform verdict's reliability counters used to be compile-time constants
    /// (`samples_parsed: Some(1), parse_failures: Some(0)`) and its agreement was left `None`, so
    /// `crates/api/src/scores_review.rs`'s `low_agreement` (:47) and `parse_failures` (:56) triage
    /// reasons could never fire on one — the triage code existed and was unreachable. They are
    /// measurements now.
    #[test]
    fn a_freeform_detail_reports_measured_counters_not_constants() {
        let o = FreeformOutcome {
            verdict: lighttrack_core::JudgeVerdict {
                score: 0.9,
                max: 1.0,
                // The model's claim, deliberately the opposite of the contract's decision below.
                pass: true,
                reasoning: "it reads well".into(),
            },
            overall: 0.65,
            pass: false,
            threshold: 0.7,
            contract_id: "freeform:0123456789abcdef".into(),
            samples: 2,
            samples_parsed: 1,
            parse_failures: 1,
            agreement: 0.5,
            cost_usd: Some(0.01),
            model: "judge-model".into(),
            latency_ms: Some(12),
            input_tokens: Some(100),
            output_tokens: Some(20),
            injection_suspected: false,
            determinism: lighttrack_engine::Determinism::Sampled,
        };
        let d = freeform_detail(&o);
        assert_eq!(d.samples_requested, Some(2));
        assert_eq!(d.samples_parsed, Some(1), "the survivor count is measured");
        assert_eq!(
            d.parse_failures,
            Some(1),
            "the drop is counted, not asserted away"
        );
        assert_eq!(
            d.agreement,
            Some(0.5),
            "agreement must be set at all — scores_review.rs:47 is gated on it being Some"
        );
        // 0.5 is at or under api::scores_review::LOW_AGREEMENT (0.7), so this row is now reachable
        // by `GET /v1/scores?needs_review=1` with reason `low_agreement` — without a line changing
        // in that module.
        assert!(d.agreement.is_some_and(|a| a <= 0.7));
        assert!(d.parse_failures.is_some_and(|n| n > 0));
        assert_eq!(d.determinism.as_deref(), Some("sampled"));
        assert_eq!(d.notes, vec!["it reads well".to_string()]);
        assert!(
            d.dimensions.is_empty(),
            "a freeform verdict has no dimensions"
        );
    }

    /// A screened verdict records that it was screened and which gate did it; its skipped dimension
    /// ships as unscored (`voided`) with the reason, never as a 0.0 a reader could take for a score.
    #[test]
    fn a_screened_verdict_says_so_and_ships_its_skipped_dimension_unscored() {
        use lighttrack_engine::{Determinism, DimScore, RubricOutcome};
        let dim = |key: &str, skipped: bool| DimScore {
            key: key.into(),
            score: 0.0,
            reasonings: vec![if skipped {
                "skipped: screened".into()
            } else {
                "exact: fail".into()
            }],
            weight: 1.0,
            floor: (!skipped).then_some(1.0),
            floor_hit: !skipped,
            voided: skipped,
            skipped,
            not_applicable: false,
            grounding: None,
        };
        let o = RubricOutcome {
            dimensions: vec![dim("answer", false), dim("style", true)],
            overall: 0.0,
            pass: false,
            cost_usd: None,
            latency_ms: Some(0),
            tokens: Some(0),
            input_tokens: Some(0),
            output_tokens: Some(0),
            model: "deterministic".into(),
            samples: 0,
            samples_parsed: 0,
            agreement: 1.0,
            parse_failures: 0,
            injection_suspected: false,
            determinism: Determinism::Exact,
            batch_size: None,
            screened: Some("answer".into()),
        };
        let d = rubric_detail(&o);
        assert!(d
            .notes
            .iter()
            .any(|n| n.contains("screened") && n.contains("'answer'")));
        let style = d
            .dimensions
            .iter()
            .find(|x| x.key == "style")
            .expect("style");
        assert!(style.voided && style.reasoning[0].contains("skipped"));
    }
}
