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

#[cfg(test)]
mod tests {
    use super::*;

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
