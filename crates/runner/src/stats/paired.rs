//! The verdict math behind "B beats A": a **paired** per-case test against the previous run, the
//! absolute-floor test against the benchmark's `baseline_score`, and the family-wise correction that
//! keeps a six-target comparison from tripping a false `regressed` a quarter of the time.
//!
//! The paired arithmetic itself (`paired_z`, `paired_deltas`, [`ALPHA`]) lives in
//! `lighttrack_core::stats::paired`, shared with the web viewer — see that module for why paired,
//! and [`super::cases`] for why "the same cases" is checked as identity rather than as a count.
//! This module owns what the runner *calls* the result: the run-status vocabulary, the floor test,
//! and the correction across a run's targets.

use serde_json::{json, Value};

use super::cases::{paired_deltas_by_case, CaseScore, PairedByCase, Unpairable};
use super::normal::{bonferroni_alpha, bonferroni_z};
use super::{Summary, EPS};

pub(crate) use lighttrack_core::stats::paired::{paired_deltas, paired_z, ALPHA};
use lighttrack_core::stats::PowerBlock;

/// A run's verdict, with the evidence that produced it. Every field is reported, so a reader can
/// see *which* test decided and how much was left of α after the correction.
#[derive(Debug, Clone)]
pub(crate) struct SigVerdict {
    /// `regressed` | `passed` | `no_baseline` — the unchanged run-status vocabulary.
    pub(crate) status: &'static str,
    /// The strongest test that ran: `paired-z`, `unpaired-ci`, `scalar`, or `none`.
    pub(crate) method: &'static str,
    /// The n<2 path, where there is no stderr and we fall back to a plain scalar compare.
    pub(crate) scalar_fallback: bool,
    /// Per-comparison α left after the family-wise correction.
    pub(crate) alpha: f64,
    /// Family size the correction was applied over.
    pub(crate) comparisons: usize,
    /// Two-sided p of the paired test, when one ran.
    pub(crate) p_value: Option<f64>,
    /// Mean per-case change vs the previous run, when pairing was possible.
    pub(crate) mean_delta: Option<f64>,
    /// Cases the paired test actually ran over — the intersection, not this run's case count. The
    /// figure that belongs in a power disclosure; `summary.n` is a different number.
    pub(crate) paired_cases: Option<usize>,
    /// Cases judged by only one of the two runs, and so left out of the paired test.
    pub(crate) paired_dropped: Option<usize>,
    /// Sample standard deviation of the paired deltas: what the power disclosure is computed from.
    pub(crate) sd_paired: Option<f64>,
    /// Honest limitations of this particular verdict, in plain words.
    pub(crate) caveats: Vec<String>,
}

/// What the by-case pairing produced, handed to [`verdict`] so the reduced n and the subset are
/// disclosed *inside* the function that builds the caveats rather than by whoever remembers to.
pub(crate) struct PairedEvidence<'a> {
    pub(crate) pairing: &'a PairedByCase,
    /// The baseline run's `cases` array was a bounded preview (`attach_cases` keeps the FIRST
    /// `MAX_LOGGED_CASES`), so the pairing can only ever have covered that prefix.
    pub(crate) preview_limited: bool,
}

/// The run verdict. `baseline` is the benchmark's absolute floor (`baseline_score`); `s` summarizes
/// this run's per-case scores; `ev` is the by-case pairing against the previous comparable run, when
/// one was found; `m` is the family size for the correction (targets in a compare run, else 1).
///
/// Two tests, deliberately composed so the change can only *add* detection, never remove it:
/// 1. **Absolute floor** — the existing CI-excludes-baseline test, now at the corrected critical z.
/// 2. **Paired drop** — a significant negative mean delta vs the previous run.
///
/// `regressed` if either fires. The paired test gates on its own: when a comparable previous run
/// exists, a significant drop is `regressed` and anything else is `passed` — with or without a
/// `baseline_score`, because the previous run IS a baseline. A set `baseline_score` adds the floor
/// test, and either firing is `regressed`. Only with neither is the status `no_baseline`.
pub(crate) fn verdict(
    baseline: Option<f64>,
    s: &Summary,
    ev: Option<&PairedEvidence>,
    m: usize,
) -> SigVerdict {
    let alpha = bonferroni_alpha(ALPHA, m);
    let z_crit = bonferroni_z(ALPHA, m);
    let mut v = SigVerdict {
        status: "no_baseline",
        method: "none",
        scalar_fallback: false,
        alpha,
        comparisons: m,
        p_value: None,
        mean_delta: None,
        paired_cases: None,
        paired_dropped: None,
        sd_paired: None,
        caveats: Vec::new(),
    };

    // 1. Absolute floor against the benchmark's baseline_score.
    if let Some(b) = baseline {
        if s.n < 2 {
            v.scalar_fallback = true;
            v.method = "scalar";
            v.status = if s.mean + EPS < b {
                "regressed"
            } else {
                "passed"
            };
            v.caveats.push(format!(
                "scalar fallback: n={} gives no stderr, so this is a bare mean compare, not a test",
                s.n
            ));
        } else {
            v.method = "unpaired-ci";
            let upper = s.mean + z_crit * s.stderr;
            v.status = if upper + EPS < b {
                "regressed"
            } else {
                "passed"
            };
        }
        // Bullet 3 of the honesty ledger: `baseline_score` is a scalar with no recorded stderr, so
        // this test treats it as a known constant. It is not one — it came from a run with its own
        // sampling error. The paired test below is the fix; where it can't run, this stands.
        v.caveats.push(
            "baseline_score is treated as a known constant: it carries no stderr, so this run's \
             uncertainty is accounted for and the baseline's is not"
                .to_string(),
        );
    }

    // 2. Paired per-case test against the previous comparable run, over the cases BOTH runs judged.
    match ev.and_then(|e| paired_z(&e.pairing.deltas).map(|z| (e, z))) {
        Some((e, (mean_delta, _z, p))) => {
            v.method = "paired-z";
            v.mean_delta = Some(mean_delta);
            v.p_value = Some(p);
            v.paired_cases = Some(e.pairing.retained);
            v.paired_dropped = Some(e.pairing.dropped);
            v.sd_paired = Some(Summary::of(&e.pairing.deltas).stdev);
            if mean_delta < 0.0 && p < alpha {
                v.status = "regressed";
            } else if v.status != "regressed" {
                // No significant drop; a floor that already fired keeps its regression.
                v.status = "passed";
            }
            // An intersection is a valid paired test over fewer cases, so it is reported — with the
            // count it actually ran over, because `n` elsewhere in the report is this run's case
            // count and a reader who takes it for the paired n overstates the power by that gap.
            if e.pairing.is_subset() {
                v.caveats.push(e.pairing.subset_caveat());
            }
            if e.preview_limited {
                v.caveats.push(
                    "the previous run's report logged only a bounded preview of its cases (the \
                     FIRST of them), so this pairing is over that prefix — the same cases in both \
                     runs, and therefore a valid paired test, but a systematic subset rather than a \
                     random one"
                        .to_string(),
                );
            }
            if baseline.is_none() {
                v.caveats.push(
                    "no baseline_score: gated on the paired comparison with the previous run \
                     alone, with no absolute floor"
                        .to_string(),
                );
            }
        }
        None if baseline.is_some() => v.caveats.push(
            "no comparable previous run with matching cases — fell back to the unpaired test \
             against baseline_score, which has less power"
                .to_string(),
        ),
        None => {}
    }

    if m > 1 {
        v.caveats.push(format!(
            "family-wise correction: Bonferroni over {m} targets, per-comparison α={alpha:.4} \
             (z={z_crit:.3}). Conservative by design — it trades power for not calling a false \
             regression; raise the case count to recover the power"
        ));
    }
    v
}

/// Layer the verdict's evidence onto a run report as a `significance` block. Additive JSON — old
/// runs simply lack the key — and it **names the correction method**, because a corrected verdict a
/// reader can't identify is indistinguishable from an uncorrected one.
pub(crate) fn annotate_verdict(report: &mut Value, v: &SigVerdict) {
    let correction = if v.comparisons > 1 {
        json!(format!(
            "Bonferroni (m={}, family-wise α={ALPHA})",
            v.comparisons
        ))
    } else {
        json!("none (single comparison)")
    };
    if let Some(obj) = report.as_object_mut() {
        obj.insert(
            "significance".into(),
            json!({
                "method": v.method,
                "family_wise_correction": correction,
                "alpha_per_comparison": (v.alpha * 1e6).round() / 1e6,
                "comparisons": v.comparisons,
                "p_value": v.p_value.map(|p| (p * 1e6).round() / 1e6),
                "mean_delta_vs_previous": v.mean_delta.map(|d| (d * 1000.0).round() / 1000.0),
                // The paired test's own n and what it left out. `n` elsewhere on the report is this
                // run's case count, which is the same number only when both runs judged the same
                // cases — the assumption this whole block exists to stop being made silently.
                "paired_cases": v.paired_cases,
                "paired_cases_dropped": v.paired_dropped,
                "caveats": v.caveats,
            }),
        );
        // What the paired test could have seen, at the α this verdict tested at. Only a paired
        // verdict has one: against a fixed score or with no baseline there are no deltas to size.
        if let Some(power) = power_block(v) {
            obj["significance"]["power"] = json!(power);
        }
    }
}

/// The power disclosure for a paired verdict: the verdict's own α and its own paired n, never
/// recomputed from the run's case count or the family size.
pub(crate) fn power_block(v: &SigVerdict) -> Option<PowerBlock> {
    let (sd, n) = (v.sd_paired?, v.paired_cases?);
    PowerBlock::from_sd(sd, n, v.alpha).map(PowerBlock::rounded)
}

/// A tested "B beats A", with the sample it rests on.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Superiority {
    pub(crate) mean_delta: f64,
    pub(crate) p: f64,
    pub(crate) significant: bool,
    /// Cases both targets judged — the n of THIS test, and the only n that belongs beside its p.
    pub(crate) retained: usize,
    /// Cases judged by exactly one of the two, and therefore not in the test.
    pub(crate) dropped: usize,
}

/// Is the gap between the top two targets real? A **paired** two-target test over the cases both
/// were scored on — matched by case id, so "both" means both and not "the same number of them" — at
/// α corrected over every pair a "best" claim implicitly chose between (`m·(m−1)/2`; the claim is
/// post-hoc, so the whole family counts).
///
/// `Err` carries *which* refusal it was, because "they share no cases", "one of them scored nothing"
/// and "they share exactly one case" are three different things to tell an operator.
pub(crate) fn superiority(
    top: &[CaseScore],
    runner_up: &[CaseScore],
    n_targets: usize,
) -> Result<Superiority, Unpairable> {
    let pairing = paired_deltas_by_case(top, runner_up)?;
    let (mean_delta, _z, p) =
        paired_z(&pairing.deltas).ok_or(Unpairable::TooFewShared(pairing.retained))?;
    let pairs = n_targets * n_targets.saturating_sub(1) / 2;
    Ok(Superiority {
        mean_delta,
        p,
        significant: mean_delta > 0.0 && p < bonferroni_alpha(ALPHA, pairs.max(1)),
        retained: pairing.retained,
        dropped: pairing.dropped,
    })
}

#[cfg(test)]
mod tests {
    use super::super::cases::values;
    use super::*;

    fn near(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() < tol
    }

    fn ev(p: &PairedByCase) -> PairedEvidence<'_> {
        PairedEvidence {
            pairing: p,
            preview_limited: false,
        }
    }

    fn cs(pairs: &[(u32, f64)]) -> Vec<CaseScore> {
        pairs.iter().map(|&(c, s)| CaseScore::new(c, s)).collect()
    }

    /// Scores over cases 1..n, the shape a run with no errored cell produces.
    fn seq(scores: &[f64]) -> Vec<CaseScore> {
        scores
            .iter()
            .enumerate()
            .map(|(i, s)| CaseScore::new(i as u32 + 1, *s))
            .collect()
    }

    fn pair(run: &[f64], base: &[f64]) -> PairedByCase {
        paired_deltas_by_case(&seq(run), &seq(base)).expect("same case set")
    }

    #[test]
    fn paired_test_catches_a_drop_the_unpaired_ci_misses() {
        // Hard-and-easy cases: scores span 0.2..0.95, so the unpaired CI on the mean is wide.
        let base = [0.95, 0.90, 0.55, 0.25, 0.85, 0.60, 0.30, 0.90];
        let run: Vec<f64> = base.iter().map(|b| b - 0.08).collect(); // every case dropped 0.08
        let s = Summary::of(&run);
        // Unpaired alone: the CI on the mean straddles the baseline → "passed" (no evidence).
        let unpaired = verdict(Some(0.6625), &s, None, 1);
        assert_eq!(
            unpaired.status, "passed",
            "between-case spread swamps a real 0.08 drop"
        );
        // Paired: every delta is exactly −0.08 → overwhelming evidence → regressed.
        let p = pair(&run, &base);
        let paired = verdict(Some(0.6625), &s, Some(&ev(&p)), 1);
        assert_eq!(paired.status, "regressed");
        assert_eq!(paired.method, "paired-z");
        assert!(near(paired.mean_delta.unwrap(), -0.08, 1e-9));
        assert_eq!(paired.p_value, Some(0.0));
        assert_eq!(paired.paired_cases, Some(8), "the test's own n is reported");
        assert_eq!(paired.paired_dropped, Some(0));
        assert!(
            !paired.caveats.iter().any(|c| c.contains("judged by both")),
            "nothing was dropped, so no subset caveat: {:?}",
            paired.caveats
        );
    }

    /// A paired verdict says what it could have seen, at ITS α; a verdict with no paired test has
    /// no deltas to size and so carries no power block at all.
    #[test]
    fn a_paired_verdict_carries_its_power_and_an_unpaired_one_does_not() {
        let base = [0.9, 0.8, 0.5, 0.3, 0.8, 0.6, 0.3, 0.9];
        let run = [0.8, 0.9, 0.5, 0.2, 0.9, 0.5, 0.4, 0.8];
        let s = Summary::of(&run);
        let p = pair(&run, &base);
        // Four targets: the per-comparison α is 0.0125, and the block must carry that one.
        let paired = verdict(None, &s, Some(&ev(&p)), 4);
        let mut report = json!({});
        annotate_verdict(&mut report, &paired);
        let power = &report["significance"]["power"];
        assert_eq!(power["paired_cases"], json!(8));
        assert_eq!(power["power"], json!(0.8));
        assert_eq!(power["alpha_per_comparison"], json!(0.0125));
        assert_eq!(
            power["alpha_per_comparison"], report["significance"]["alpha_per_comparison"],
            "the block uses the α the verdict used"
        );
        let sd = Summary::of(&p.deltas).stdev;
        let want = lighttrack_core::stats::detectable_delta(sd, 8, 0.0125, 0.8).unwrap();
        assert!(near(power["detectable_drop"].as_f64().unwrap(), want, 1e-4));
        assert!(power["cases_for"]["0.05"].as_u64().unwrap() > 8);

        for unpaired in [verdict(Some(0.6), &s, None, 1), verdict(None, &s, None, 1)] {
            let mut report = json!({});
            annotate_verdict(&mut report, &unpaired);
            assert!(
                report["significance"].get("power").is_none(),
                "no paired test, no power block: {report}"
            );
        }
    }

    #[test]
    fn paired_improvement_never_reads_as_a_regression() {
        let base = [0.5, 0.6, 0.4, 0.7];
        let run = [0.6, 0.7, 0.5, 0.8];
        let s = Summary::of(&run);
        let p = pair(&run, &base);
        let v = verdict(Some(0.5), &s, Some(&ev(&p)), 1);
        assert_eq!(v.status, "passed");
        assert!(v.mean_delta.unwrap() > 0.0);
    }

    #[test]
    fn family_wise_correction_raises_the_bar_across_targets() {
        // A run whose mean is 2.2 stderrs below baseline: significant alone (z_crit 1.96), NOT
        // significant once corrected across 6 targets (z_crit 2.638). mean 0.5, stderr 0.05,
        // baseline 0.61 → upper(m=1) = 0.5 + 1.96·0.05 = 0.598 < 0.61 → regressed.
        //                → upper(m=6) = 0.5 + 2.638·0.05 = 0.6319 > 0.61 → passed.
        let s = Summary {
            n: 25,
            mean: 0.5,
            stdev: 0.25,
            stderr: 0.05,
        };
        assert_eq!(verdict(Some(0.61), &s, None, 1).status, "regressed");
        let corrected = verdict(Some(0.61), &s, None, 6);
        assert_eq!(
            corrected.status, "passed",
            "one of six targets needs stronger evidence"
        );
        assert!(near(corrected.alpha, 0.05 / 6.0, 1e-12));
        assert!(
            corrected.caveats.iter().any(|c| c.contains("Bonferroni")),
            "the correction must be disclosed, not silently applied"
        );
        // A genuinely large regression still trips at m = 6 — the gate is not disarmed.
        let bad = Summary {
            n: 25,
            mean: 0.5,
            stdev: 0.25,
            stderr: 0.05,
        };
        assert_eq!(verdict(Some(0.80), &bad, None, 6).status, "regressed");
    }

    #[test]
    fn baseline_uncertainty_is_always_disclosed() {
        let s = Summary::of(&[0.7, 0.8, 0.75]);
        let v = verdict(Some(0.6), &s, None, 1);
        assert!(v.caveats.iter().any(|c| c.contains("known constant")));
        assert!(
            v.caveats
                .iter()
                .any(|c| c.contains("no comparable previous run")),
            "the unpaired fallback must be flagged as such"
        );
        // No baseline at all → nothing claimed, no caveats about a comparison that didn't happen.
        let none = verdict(None, &s, None, 1);
        assert_eq!(none.status, "no_baseline");
        assert_eq!(none.method, "none");
        assert!(none.caveats.is_empty());
    }

    /// Was `paired_stats_report_but_do_not_gate_without_a_baseline`: a missing `baseline_score` used
    /// to opt out of gating, which left a paired test against real history unable to fail a build.
    /// The standard is "regressed if EITHER test fires" — the paired test gates on its own.
    #[test]
    fn a_paired_drop_regresses_without_a_baseline_score() {
        let base = [0.9, 0.9, 0.9, 0.9];
        let run = [0.1, 0.1, 0.1, 0.1];
        let p = pair(&run, &base);
        let v = verdict(None, &Summary::of(&run), Some(&ev(&p)), 1);
        assert_eq!(v.status, "regressed", "the previous run is the baseline");
        assert_eq!(v.method, "paired-z");
        assert!(near(v.mean_delta.unwrap(), -0.8, 1e-9));
        assert!(v.caveats.iter().any(|c| c.contains("no baseline_score")));
    }

    #[test]
    fn no_paired_drop_passes_without_a_baseline_score() {
        let base = [0.5, 0.7, 0.6, 0.8];
        let run = [0.5, 0.7, 0.6, 0.8];
        let p = pair(&run, &base);
        let v = verdict(None, &Summary::of(&run), Some(&ev(&p)), 1);
        assert_eq!(v.status, "passed");
        assert_eq!(v.method, "paired-z");
    }

    /// Composition only adds detection: the floor firing is a regression even when the paired test
    /// against the previous run sees no change (the previous run was already below the floor).
    #[test]
    fn the_floor_firing_regresses_even_when_the_paired_test_does_not() {
        let base = [0.30, 0.32, 0.28, 0.30];
        let run = [0.30, 0.32, 0.28, 0.30];
        let p = pair(&run, &base);
        let v = verdict(Some(0.9), &Summary::of(&run), Some(&ev(&p)), 1);
        assert!(
            near(v.p_value.unwrap(), 1.0, 1e-6),
            "the paired test saw no change"
        );
        assert_eq!(v.status, "regressed", "but the floor fired");
    }

    #[test]
    fn superiority_needs_real_separation() {
        // Two targets 0.01 apart with the gap flapping in sign: no significant winner.
        let a = [0.80, 0.70, 0.90, 0.60, 0.85];
        let b = [0.79, 0.72, 0.88, 0.61, 0.84];
        let r = superiority(&seq(&a), &seq(&b), 2).expect("same cases");
        assert!(r.mean_delta > 0.0 && r.mean_delta < 0.02);
        assert!(
            !r.significant,
            "a 0.01 gap with overlapping noise is not a winner (p={})",
            r.p
        );
        assert_eq!((r.retained, r.dropped), (5, 0));
        // A consistent 0.15 lead on every case IS separation.
        let a2: Vec<f64> = b.iter().map(|x| x + 0.15).collect();
        let r = superiority(&seq(&a2), &seq(&b), 2).expect("same cases");
        assert!(near(r.mean_delta, 0.15, 1e-9) && r.significant);
        // Six targets ⇒ 15 implicit pairwise choices ⇒ a stricter bar, still cleared here.
        assert!(
            superiority(&seq(&a2), &seq(&b), 6)
                .expect("same cases")
                .significant
        );
        // **Disjoint** case sets → no claim at all, and the refusal says which one it is. (This
        // assertion used to read `superiority(&a2, &b[..3], 2).is_none()` — a shorter *vector*,
        // which under by-case pairing is cases 1..3 of the same ladder and pairs perfectly well on
        // the overlap. It now pins the thing it always claimed to: a difference of case IDENTITY.)
        let elsewhere = cs(&[(90, 0.5), (91, 0.6), (92, 0.7)]);
        assert_eq!(
            superiority(&seq(&a2), &elsewhere, 2).unwrap_err(),
            Unpairable::Disjoint
        );
        // …and the case the old assertion actually exercised: a shorter vector over a PREFIX of the
        // same cases is a valid test over the intersection, with the drop counted.
        let short = superiority(&seq(&a2), &seq(&b[..3]), 2).expect("cases 1..3 overlap");
        assert_eq!((short.retained, short.dropped), (3, 2));
        assert!(near(short.mean_delta, 0.15, 1e-9));
    }

    /// **The headline, at the level of the test that decides `best`.** Two targets that each errored
    /// on a different case: equal counts, offset case sets. Positional pairing sees a flat +0.15 on
    /// every case — zero stderr, p = 0, a *certain* win — between two targets that scored
    /// identically on every case they both judged.
    #[test]
    fn superiority_never_pairs_two_different_cases() {
        let d = [0.10, 0.25, 0.40, 0.55, 0.70, 0.85]; // a difficulty ladder
        let a = cs(&[(2, d[1]), (3, d[2]), (4, d[3]), (5, d[4]), (6, d[5])]); // errored case 1
        let b = cs(&[(1, d[0]), (2, d[1]), (3, d[2]), (4, d[3]), (5, d[4])]); // errored case 6
        assert_eq!(a.len(), b.len(), "the old count check would have passed");
        let r = superiority(&a, &b, 2).expect("cases 2..5 overlap");
        assert!(
            !r.significant && near(r.mean_delta, 0.0, 1e-12),
            "identical on every shared case — there is nothing to separate: {r:?}"
        );
        assert_eq!(
            (r.retained, r.dropped),
            (4, 2),
            "the reduced n and the drop both travel with the claim"
        );
    }

    /// Sharing exactly one case is not the same refusal as sharing none, and neither is silence.
    #[test]
    fn superiority_says_which_refusal_it_is() {
        let a = cs(&[(1, 0.9), (2, 0.9), (3, 0.9)]);
        assert_eq!(
            superiority(&a, &cs(&[(3, 0.1), (7, 0.1)]), 2).unwrap_err(),
            Unpairable::TooFewShared(1)
        );
        assert_eq!(superiority(&a, &[], 2).unwrap_err(), Unpairable::Empty);
        assert_eq!(
            superiority(&a, &cs(&[(1, 0.1), (1, 0.2), (2, 0.3)]), 2).unwrap_err(),
            Unpairable::DuplicateCaseIds
        );
    }

    /// A subset pairing and a preview-limited baseline are both disclosed on the verdict, with the
    /// paired test's own n — never this run's case count, which is the larger, flattering number.
    #[test]
    fn a_subset_pairing_is_disclosed_with_its_real_n() {
        // This run judged cases 1..6; the baseline only recorded 1..4.
        let run = seq(&[0.5, 0.5, 0.5, 0.5, 0.5, 0.5]);
        let base = seq(&[0.7, 0.7, 0.7, 0.7]);
        let p = paired_deltas_by_case(&run, &base).expect("cases 1..4 overlap");
        let s = Summary::of(&values(&run));
        assert_eq!(s.n, 6, "the run's own n is six");
        let v = verdict(
            Some(0.4),
            &s,
            Some(&PairedEvidence {
                pairing: &p,
                preview_limited: true,
            }),
            1,
        );
        assert_eq!(v.paired_cases, Some(4), "the test ran over four, not six");
        assert_eq!(v.paired_dropped, Some(2));
        assert!(
            v.caveats.iter().any(|c| c.contains("judged by both")),
            "a subset pairing must say so: {:?}",
            v.caveats
        );
        assert!(
            v.caveats.iter().any(|c| c.contains("bounded preview")),
            "a preview-limited baseline must say so: {:?}",
            v.caveats
        );
        // …and both facts reach the report, not just the in-memory verdict.
        let mut report = json!({ "mode": "compare" });
        annotate_verdict(&mut report, &v);
        assert_eq!(report["significance"]["paired_cases"], json!(4));
        assert_eq!(report["significance"]["paired_cases_dropped"], json!(2));
    }

    /// The gate and the viewer's diff page are one test, not two that usually agree: on a fixture
    /// the gate calls `regressed`, `paired_compare` says `worse` with the same n, mean and p — and
    /// on one it calls `passed`, it does not say `worse`.
    #[test]
    fn the_gate_and_paired_compare_agree() {
        use lighttrack_core::stats::{paired_compare, Direction};
        // Mixed-size drops over cases 1..8, plus a case 9 only the previous run judged.
        let prev = cs(&[
            (1, 0.90),
            (2, 0.80),
            (3, 0.60),
            (4, 0.70),
            (5, 0.85),
            (6, 0.40),
            (7, 0.75),
            (8, 0.65),
            (9, 0.50),
        ]);
        let run = seq(&[0.82, 0.71, 0.55, 0.58, 0.80, 0.33, 0.69, 0.52]);
        let p = paired_deltas_by_case(&run, &prev).expect("cases 1..8 overlap");
        let gate = verdict(None, &Summary::of(&values(&run)), Some(&ev(&p)), 1);
        assert_eq!(gate.status, "regressed");
        let viewer = paired_compare(&prev, &run);
        assert_eq!(viewer.direction, Direction::Worse);
        assert_eq!(Some(viewer.paired_cases), gate.paired_cases);
        assert_eq!(Some(viewer.dropped), gate.paired_dropped);
        assert_eq!(viewer.mean_delta, gate.mean_delta);
        assert_eq!(viewer.p_value, gate.p_value);
        assert_eq!(viewer.alpha, gate.alpha);
        assert!(
            viewer.reason.is_some(),
            "case 9 was dropped, so the caveat travels"
        );

        let flat = seq(&[0.91, 0.79, 0.61, 0.69, 0.86, 0.39, 0.76, 0.64]);
        let p = paired_deltas_by_case(&flat, &prev).expect("cases 1..8 overlap");
        let gate = verdict(None, &Summary::of(&values(&flat)), Some(&ev(&p)), 1);
        assert_eq!(gate.status, "passed");
        let viewer = paired_compare(&prev, &flat);
        assert_eq!(viewer.direction, Direction::NoSignificantChange);
        assert_eq!(viewer.p_value, gate.p_value);
    }
}
