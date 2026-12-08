//! The `--gate` exit-code contract for `lt-runner bench`. A benchmark used as a CI gate must fail
//! the build when quality regresses; a plain run must not. This maps the honest run status (from the
//! significance verdict) to a process exit code so a pipeline step can branch on it.

/// A target regressed against its baseline → fail the build.
pub(crate) const EXIT_REGRESSED: i32 = 3;
/// No baseline (or no scored run) to gate against → distinct code, so CI can treat "unverified"
/// differently from a real regression (e.g. warn instead of hard-fail).
pub(crate) const EXIT_NO_BASELINE: i32 = 4;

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
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct GateDecision {
    pub(crate) code: i32,
    pub(crate) reason: Option<String>,
}

/// The `judge_trust.trust` the API reported for the benchmark's `(rubric, judge)` pair, or `None`
/// when it could not be read or the server does not report it (an older API, or the calibration
/// store unavailable). Best-effort: a trust lookup that fails must not turn a verdict into an error.
pub(crate) fn fetch_judge_trust(
    cli: &crate::cli::Cli,
    http: &reqwest::blocking::Client,
    benchmark_id: &str,
) -> Option<String> {
    let path = format!("/v1/benchmarks/{benchmark_id}/gate");
    match crate::http::get::<serde_json::Value>(cli, http, &path) {
        Ok(v) => v["judge_trust"]["trust"].as_str().map(str::to_string),
        Err(e) => {
            eprintln!("gate: could not read judge trust ({e:#})");
            None
        }
    }
}

/// Fold the judge's trust into the exit code. A `regressed` verdict is only as believable as the
/// judge that produced it: from a judge nobody has checked against a human (`unknown`, or a server
/// that does not say) or one that failed its bar (`untrusted`), it is **unverified** (exit 4) with
/// the reason, not a hard failure. A `passed` verdict stays a pass but carries the same caveat — a
/// green build must not be silently green. `trusted` changes nothing.
pub(crate) fn decide(status: &str, trust: Option<&str>) -> GateDecision {
    let code = gate_exit_code(status);
    let why = match trust {
        Some("trusted") => return GateDecision { code, reason: None },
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unproven_judge_cannot_fail_the_build_but_a_trusted_one_can() {
        assert_eq!(decide("regressed", Some("trusted")).code, EXIT_REGRESSED);
        for t in [Some("untrusted"), Some("unknown"), None, Some("weird")] {
            let d = decide("regressed", t);
            assert_eq!(d.code, EXIT_NO_BASELINE, "{t:?}");
            assert!(d.reason.unwrap().contains("regressed"));
        }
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
