//! The `--gate` exit-code contract for `lt-runner bench`. A benchmark used as a CI gate must fail
//! the build when quality regresses; a plain run must not. This maps the honest run status (from the
//! significance verdict) to a process exit code so a pipeline step can branch on it.

/// A target regressed against its baseline → fail the build.
pub(crate) const EXIT_REGRESSED: i32 = 3;
/// No baseline (or no scored run) to gate against → distinct code, so CI can treat "unverified"
/// differently from a real regression (e.g. warn instead of hard-fail).
pub(crate) const EXIT_NO_BASELINE: i32 = 4;

/// The trust value for a benchmark whose rubric has no model-judged dimension.
pub(crate) const TRUST_NOT_APPLICABLE: &str = "not_applicable";

/// Map a run's final status to a `--gate` exit code. Only `passed` → 0.
///
/// `partial` (a run halted by `--max-cost`, or with cases that got no verdict), `cancelled` (a run
/// an operator stopped) and `aborted` (a run the cost pre-flight refused to start) are
/// **unverified**, not passing: they gate exactly like `no_baseline`, so a CI step can never read a
/// run that judged 30% of its cases as a green build. So is any status this build does not
/// recognise, including an empty one — a green build is something a run earns by name.
pub(crate) fn gate_exit_code(status: &str) -> i32 {
    match status {
        "passed" => 0,
        "regressed" => EXIT_REGRESSED,
        _ => EXIT_NO_BASELINE,
    }
}

/// What `--gate` decides once the judge's trust is known: the exit code and, when trust changed or
/// qualified the outcome, the reason to print.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GateDecision {
    pub(crate) code: i32,
    pub(crate) reason: Option<String>,
}

/// What the API's gate said about the judge behind a benchmark's latest verdict, plus the floor
/// caveat it attached. `trust` is `None` when it could not be read or the server does not report it
/// (an older API, or the calibration store unavailable).
#[derive(Debug, Default, Clone)]
pub(crate) struct JudgeTrust {
    pub(crate) trust: Option<String>,
    pub(crate) reasons: Vec<String>,
    /// The 95% interval on the deciding calibration's κ, as the API reported it (`{lo, hi,
    /// decided, labels_to_decide?, method}`). Copied into the gate report; never read by `decide`.
    pub(crate) interval: Option<serde_json::Value>,
    /// `GET /gate`'s `caveat`: why the stored baseline could not be compared, when it could not.
    pub(crate) gate_caveat: Option<String>,
    /// Which labels the trust was measured against (M32): absent or `human`, or
    /// `outcome:<policy>@v<n>`. Printed, never decided on — see [`crate::gate_outcome`].
    pub(crate) label_source: Option<String>,
}

/// Whether anything model-judged decides this benchmark's score: a freeform benchmark (no stored
/// rubric) always is; a structured rubric is only when it carries an `llm` or `grounding`
/// dimension. Every other kind is a local or sandboxed check that no judge model ever sees.
pub(crate) fn rubric_is_model_judged(rubric: Option<&lighttrack_core::Rubric>) -> bool {
    rubric.is_none_or(|r| {
        r.dimensions
            .iter()
            .any(|d| d.kind.is_llm() || d.kind.is_grounding())
    })
}

/// Read the judge's trust for the benchmark's `(rubric, judge)` pair. Best-effort: a lookup that
/// fails must not turn a verdict into an error.
///
/// A deterministic rubric short-circuits to [`TRUST_NOT_APPLICABLE`] whatever the API says: the
/// API keys trust on the benchmark's `judge_model`, which is a defaulted string on a benchmark no
/// judge ever scored, and "that judge was never calibrated" is not a fact about a verdict it did
/// not produce. When the rubric cannot be read the judge is assumed to apply — the conservative
/// side, which can only downgrade a verdict, never certify one.
pub(crate) fn fetch_judge_trust(
    cli: &crate::cli::Cli,
    http: &reqwest::blocking::Client,
    benchmark_id: &str,
) -> JudgeTrust {
    let path = format!("/v1/benchmarks/{benchmark_id}/gate");
    let mut out = match crate::http::get::<serde_json::Value>(cli, http, &path) {
        Ok(v) => JudgeTrust {
            trust: v["judge_trust"]["trust"].as_str().map(str::to_string),
            reasons: v["judge_trust"]["reasons"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|r| r.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            interval: Some(v["judge_trust"]["interval"].clone()).filter(|i| i.is_object()),
            gate_caveat: v["caveat"].as_str().map(str::to_string),
            label_source: v["judge_trust"]["label_source"]
                .as_str()
                .map(str::to_string),
        },
        Err(e) => {
            eprintln!("gate: could not read judge trust ({e:#})");
            JudgeTrust::default()
        }
    };
    if !judge_applies(cli, http, benchmark_id) {
        out.trust = Some(TRUST_NOT_APPLICABLE.to_string());
        out.reasons.clear();
        out.interval = None;
        out.label_source = None;
    }
    out
}

/// Whether the benchmark's verdict rests on a judge model at all. `true` when it cannot be told.
fn judge_applies(cli: &crate::cli::Cli, http: &reqwest::blocking::Client, id: &str) -> bool {
    let read = || -> anyhow::Result<bool> {
        let b: lighttrack_core::Benchmark =
            crate::http::get(cli, http, &format!("/v1/benchmarks/{id}"))?;
        let rubric: Option<lighttrack_core::Rubric> = match &b.rubric_id {
            Some(r) => Some(crate::http::get(cli, http, &format!("/v1/rubrics/{r}"))?),
            None => None,
        };
        Ok(rubric_is_model_judged(rubric.as_ref()))
    };
    read().unwrap_or(true)
}

/// Fold the judge's trust into the exit code. A `regressed` verdict is only as believable as the
/// judge that produced it: from a judge nobody has checked against a human (`unknown`, or a server
/// that does not say) or one that failed its bar (`untrusted`), it is **unverified** (exit 4) with
/// the reason, not a hard failure. A `passed` verdict stays a pass but carries the same caveat — a
/// green build must not be silently green. `trusted` changes nothing, and neither does
/// [`TRUST_NOT_APPLICABLE`] — a mechanically scored verdict has no judge to distrust.
pub(crate) fn decide(status: &str, trust: Option<&str>) -> GateDecision {
    decide_with(status, trust, &[])
}

/// [`decide`], told which mistakes the spec's own mutation check found its rubric blind to
/// (`spec_blind`, D70); none is `decide` exactly.
///
/// A pass means "nothing this spec checks got worse", and a blind spec does not check what it says it
/// does, so its pass is **unverified**. A regression stands as it was decided: being blind to one
/// mistake does not unmake another that was caught.
pub(crate) fn decide_with(status: &str, trust: Option<&str>, spec_blind: &[&str]) -> GateDecision {
    let d = on_trust(status, trust);
    if d.code != 0 || spec_blind.is_empty() {
        return d;
    }
    let also = d.reason.map(|r| format!("; {r}")).unwrap_or_default();
    GateDecision {
        code: EXIT_NO_BASELINE,
        reason: Some(format!(
            "spec_blind: the suite's checks would pass a wrong answer ({}), so this pass proves \
             less than it says; `lt-runner spec check` names the cases{also}",
            spec_blind.join(", ")
        )),
    }
}

fn on_trust(status: &str, trust: Option<&str>) -> GateDecision {
    let code = gate_exit_code(status);
    let why = match trust {
        // Trusted, or no judge to trust: the verdict stands as the runner stated it.
        Some("trusted") | Some(TRUST_NOT_APPLICABLE) => return GateDecision { code, reason: None },
        Some("untrusted") => "the judge failed its calibration bar for this rubric",
        Some("unknown") => "the judge has never been calibrated against a human for this rubric",
        _ => {
            "the judge's trust could not be read (never-calibrated, or the API does not report it)"
        }
    };
    match code {
        EXIT_REGRESSED => GateDecision {
            code: EXIT_NO_BASELINE,
            reason: Some(format!(
                "'regressed' is not trusted — {why}; reporting unverified instead of failing the build"
            )),
        },
        0 => GateDecision {
            code,
            reason: Some(format!("caveat: passed, but {why}")),
        },
        _ => GateDecision { code, reason: None },
    }
}

/// Fold an explicitly passed `--baseline` that was not used into the decision. `why` names what
/// kept it out (a digest mismatch, an unreadable file, a refused seed); `None` leaves `d` as it is.
///
/// A pass becomes **unverified**: the operator asked for a comparison against that baseline, and a
/// green build resting on whatever else happened to run (the scalar floor) would claim a test that
/// did not happen. A regression stays a regression — composition only adds detection, and a floor
/// that fired is evidence whether or not the baseline arrived.
/// The exit code of a run that produced no measurement at all — an error, not a verdict.
pub(crate) const EXIT_ERROR: i32 = 1;

/// A run in which no target judged a single case measured nothing: every target errored or was
/// unreachable. Reporting that as `unverified` would let a CI that only warns on 4 stay green while
/// the service under test is down, so it is an error (exit 1) whatever the history says.
pub(crate) fn nothing_judged(d: GateDecision, judged_per_target: &[u64]) -> GateDecision {
    if judged_per_target.is_empty() || judged_per_target.iter().any(|&n| n > 0) {
        return d;
    }
    GateDecision {
        code: EXIT_ERROR,
        reason: Some(
            "no target judged a single case (every call errored or the target was unreachable), \
             so this run measured nothing; an error, not a verdict"
                .into(),
        ),
    }
}

pub(crate) fn unused_baseline(d: GateDecision, why: Option<&str>) -> GateDecision {
    match (why, d.code) {
        (None, _) | (Some(_), EXIT_REGRESSED) => d,
        (Some(why), _) => GateDecision {
            code: EXIT_NO_BASELINE,
            reason: Some(format!(
                "{why}, so the comparison the run was asked to make did not happen; unverified, \
                 whatever else passed"
            )),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_that_judged_nothing_is_an_error_not_a_verdict() {
        let ok = decide("no_baseline", None);
        assert_eq!(nothing_judged(ok.clone(), &[0, 0]).code, EXIT_ERROR);
        // One target measured something: the decision stands.
        assert_eq!(nothing_judged(ok.clone(), &[0, 3]).code, ok.code);
        // No runs at all is not this case (the caller reports what it has).
        assert_eq!(nothing_judged(ok.clone(), &[]).code, ok.code);
    }

    #[test]
    fn an_unproven_judge_cannot_fail_the_build_but_a_trusted_one_can() {
        assert_eq!(decide("regressed", Some("trusted")).code, EXIT_REGRESSED);
        for t in [Some("untrusted"), Some("unknown"), None, Some("weird")] {
            let d = decide("regressed", t);
            assert_eq!(d.code, EXIT_NO_BASELINE, "{t:?}");
            assert!(d.reason.unwrap().contains("regressed"));
        }
    }

    /// A rubric with no `llm`/`grounding` dimension is scored mechanically: no judge produced the
    /// verdict, so "is the judge calibrated?" has no subject. Its `regressed` must fail the build
    /// (exit 3) and its `passed` must carry no judge caveat — downgrading a deterministic regression
    /// to "unverified" for want of a judge calibration is a gate that cannot fire.
    #[test]
    fn a_deterministic_verdict_is_not_downgraded_for_want_of_a_judge() {
        assert_eq!(
            decide("regressed", Some(TRUST_NOT_APPLICABLE)),
            GateDecision {
                code: EXIT_REGRESSED,
                reason: None
            }
        );
        assert_eq!(
            decide("passed", Some(TRUST_NOT_APPLICABLE)),
            GateDecision {
                code: 0,
                reason: None
            }
        );
        assert_eq!(
            decide("no_baseline", Some(TRUST_NOT_APPLICABLE)).code,
            EXIT_NO_BASELINE
        );
    }

    /// An explicitly passed `--baseline` that was not used means the run was not the comparison the
    /// operator asked for: a pass on whatever else was left (the scalar floor) is unverified, with
    /// the reason. A regression stays one — a missing baseline never weakens a test that fired.
    #[test]
    fn an_unused_baseline_turns_a_pass_into_unverified_but_never_softens_a_regression() {
        let why = "baseline b.json was recorded for a different spec; not used";
        let d = unused_baseline(decide("passed", Some("trusted")), Some(why));
        assert_eq!(d.code, EXIT_NO_BASELINE);
        assert!(
            d.reason.as_deref().is_some_and(|r| r.contains(why)),
            "{d:?}"
        );
        let r = unused_baseline(decide("regressed", Some("trusted")), Some(why));
        assert_eq!(r.code, EXIT_REGRESSED);
        let n = unused_baseline(decide("no_baseline", Some("trusted")), Some(why));
        assert_eq!(n.code, EXIT_NO_BASELINE);
        assert!(n.reason.as_deref().is_some_and(|r| r.contains(why)));
        let used = decide("passed", Some("trusted"));
        assert_eq!(
            unused_baseline(decide("passed", Some("trusted")), None),
            used
        );
    }

    #[test]
    fn a_pass_stays_a_pass_and_says_what_it_rests_on() {
        assert_eq!(decide("passed", Some("trusted")).reason, None);
        let d = decide("passed", Some("unknown"));
        assert_eq!(d.code, 0);
        assert!(d.reason.unwrap().contains("never been calibrated"));
        assert!(decide("passed", Some("untrusted"))
            .reason
            .unwrap()
            .contains("failed its calibration bar"));
    }

    #[test]
    fn unverified_statuses_need_no_trust_note() {
        for s in ["partial", "no_baseline", "cancelled", ""] {
            assert_eq!(
                decide(s, Some("unknown")),
                GateDecision {
                    code: EXIT_NO_BASELINE,
                    reason: None
                }
            );
        }
    }

    #[test]
    fn maps_status_to_exit_code() {
        assert_eq!(gate_exit_code("regressed"), EXIT_REGRESSED);
        assert_eq!(gate_exit_code("no_baseline"), EXIT_NO_BASELINE);
        assert_eq!(gate_exit_code("passed"), 0);
        // A cost-halted or cost-refused run is unverified — never a green build.
        assert_eq!(gate_exit_code("partial"), EXIT_NO_BASELINE);
        assert_eq!(gate_exit_code("aborted"), EXIT_NO_BASELINE);
        assert_eq!(gate_exit_code("cancelled"), EXIT_NO_BASELINE);
        // Any unrecognized/legacy/empty status is unverified, never a green build.
        assert_eq!(gate_exit_code("completed"), EXIT_NO_BASELINE);
        assert_eq!(gate_exit_code(""), EXIT_NO_BASELINE);
    }
}
