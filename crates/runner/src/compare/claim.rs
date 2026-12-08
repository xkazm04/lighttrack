use serde_json::{json, Value};

use crate::stats::{superiority, CaseScore};

/// Whether a run stopped early or left cases without a verdict, and why — the honest status a
/// partial run carries instead of a verdict it did not earn. `errored` counts cells that produced no
/// candidate: like a skipped cell, the mean over the rest says nothing about them, so the target is
/// `partial` (the gate reads it as unverified), matching rubric and simple mode.
pub(super) fn halt_status(
    cancelled: bool,
    skipped: u32,
    errored: u32,
    verdict_status: &'static str,
) -> &'static str {
    match (cancelled, skipped + errored) {
        (true, _) => "cancelled",
        (false, s) if s > 0 => "partial",
        _ => verdict_status,
    }
}

/// One target's leaderboard row: (label, mean, pass_rate, gen_cost, judge_cost, p50_ms, errored, agreement).
/// Round to 3 decimals for compact report JSON.
pub(super) fn r3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// Decide whether the leaderboard may name a **winner**, from `(label, mean, per-case scores)`.
///
/// A bare argmax over means is not a finding: two targets 0.01 apart with wide overlapping intervals
/// used to get a bold "Best mean" line. The top target is tested against the runner-up **paired**, on
/// the cases both were scored on — matched by case id, because the two vectors are compacted past
/// each target's own errored cells and so line up by count long before they line up by case — at α
/// corrected across every pair a "best" claim implicitly chose between (`m·(m−1)/2`, since the pair
/// was picked *after* seeing the means). When the separation isn't real the claim is downgraded to
/// "highest mean, not significantly ahead" — a fact about the sample, not about the models.
pub(super) fn best_claim(per_target: &[(String, f64, Vec<CaseScore>)]) -> Value {
    let mut ranked: Vec<&(String, f64, Vec<CaseScore>)> = per_target
        .iter()
        .filter(|(_, _, cs)| !cs.is_empty())
        .collect();
    if ranked.is_empty() {
        return Value::Null;
    }
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    let top = ranked[0];
    let n = per_target.len();
    let mut claim = json!({
        "label": top.0, "mean": r3(top.1), "significant": false,
        "correction": format!(
            "Bonferroni over {} target pair(s), family-wise α=0.05", (n * n.saturating_sub(1) / 2).max(1)
        ),
    });
    match ranked.get(1) {
        None => {
            claim["note"] = json!("only one target produced scores — nothing to be better than");
        }
        Some(second) => {
            claim["runner_up"] = json!(second.0);
            claim["runner_up_mean"] = json!(r3(second.1));
            match superiority(&top.2, &second.2, n) {
                Ok(s) => {
                    claim["mean_delta"] = json!(r3(s.mean_delta));
                    claim["p_value"] = json!((s.p * 1e6).round() / 1e6);
                    claim["significant"] = json!(s.significant);
                    // The n behind the claim is the cases BOTH targets judged — never either
                    // target's own count, and never the run's. A `best` line whose p came from four
                    // cases must not be read against the twelve in the table above it.
                    claim["n_cases"] = json!(s.retained);
                    claim["cases_dropped"] = json!(s.dropped);
                    if s.dropped > 0 {
                        claim["caveats"] = json!([format!(
                            "paired on the {} case(s) {} and {} were both judged on; {} case(s) \
                             were judged by only one of them and are not in this test. A target \
                             that errors on the hard cases leaves an easier intersection, so this \
                             gap generalises less than the table's case count suggests",
                            s.retained, top.0, second.0, s.dropped
                        )]);
                    }
                    if !s.significant {
                        claim["note"] = json!(
                            "no significant difference from the runner-up at the corrected α — the \
                             ranking is not decidable at this sample size"
                        );
                    }
                }
                Err(e) => {
                    // No test ran, so there is no n — `0`, not the run's case count, which would
                    // read as a test that found nothing over a full sample.
                    claim["n_cases"] = json!(0);
                    claim["note"] = json!(format!(
                        "the top two targets' gap cannot be tested — {}",
                        e.reason()
                    ));
                }
            }
        }
    }
    claim
}

#[cfg(test)]
mod halt_tests {
    use super::halt_status;

    #[test]
    fn an_errored_cell_keeps_a_target_from_reading_green() {
        assert_eq!(halt_status(false, 0, 0, "passed"), "passed");
        assert_eq!(halt_status(false, 0, 1, "passed"), "partial");
        assert_eq!(halt_status(false, 1, 0, "regressed"), "partial");
        assert_eq!(halt_status(true, 0, 3, "passed"), "cancelled");
    }
}
