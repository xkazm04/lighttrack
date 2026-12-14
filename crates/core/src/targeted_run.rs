//! A targeted re-run: a benchmark run over chosen cases only (track residue, M32).
//!
//! `lt-runner bench --cases 3,7` and `cases` on an enqueue re-run a handful of cases — the cheap
//! way to look at a red gate again. Such a run measured part of the suite, so it is **partial by
//! construction**: it is recorded with the keys below, it ends `partial`, and nothing that picks a
//! verdict or a baseline may pick it. The predicate lives here, in core, because three readers have
//! to agree on it: the runner's paired-baseline lookup, the API's gate, and the regression diff.

use serde_json::{json, Value};

/// The run-report key that marks a targeted re-run: the 1-based case indexes it ran, ascending.
pub const CASES_RUN_KEY: &str = "cases_run";
/// The run-report key that says why a run is partial when the reason is not a stop.
pub const PARTIAL_REASON_KEY: &str = "partial_reason";
/// [`PARTIAL_REASON_KEY`]'s value for a targeted re-run.
pub const PARTIAL_REASON_CASES: &str = "cases";
/// Most cases one targeted re-run may name. Past this it is a whole run wearing a subset's label.
pub const MAX_TARGETED_CASES: usize = 1000;

/// Is this run report a targeted re-run's? Such a run is never a verdict and never a baseline.
pub fn is_targeted_run(report: &Value) -> bool {
    report.get(CASES_RUN_KEY).is_some_and(|v| !v.is_null())
}

/// The case list a targeted re-run may carry: ascending, deduplicated, every index `>= 1`.
///
/// Empty is refused rather than read as "all": a request that names no case is a mistake, and
/// running the whole suite on a mistake spends the budget the flag exists to save.
pub fn normalize_cases(cases: &[u32]) -> Result<Vec<u32>, String> {
    if cases.is_empty() {
        return Err("cases must name at least one case (1-based indexes)".into());
    }
    if cases.contains(&0) {
        return Err("cases are 1-based: 0 names no case".into());
    }
    let mut out = cases.to_vec();
    out.sort_unstable();
    out.dedup();
    if out.len() > MAX_TARGETED_CASES {
        return Err(format!(
            "cases names {} cases; a targeted re-run takes at most {MAX_TARGETED_CASES} — run the \
             whole benchmark instead",
            out.len()
        ));
    }
    Ok(out)
}

/// Refuse an index past the end of the case list, naming it and the count.
pub fn check_in_range(cases: &[u32], n_cases: usize) -> Result<(), String> {
    match cases.iter().find(|c| **c as usize > n_cases) {
        Some(c) => Err(format!(
            "cases names case {c}, but the benchmark has {n_cases} case(s)"
        )),
        None => Ok(()),
    }
}

/// What a targeted re-run stamps on its report: which cases ran, that it is partial, and why.
pub fn targeted_stamp(cases: &[u32]) -> Value {
    json!({
        CASES_RUN_KEY: cases,
        "partial": true,
        PARTIAL_REASON_KEY: PARTIAL_REASON_CASES,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_case_list_is_sorted_deduplicated_and_never_empty_or_zero() {
        assert_eq!(normalize_cases(&[7, 3, 7]), Ok(vec![3, 7]));
        assert!(normalize_cases(&[]).is_err());
        let e = normalize_cases(&[2, 0]).expect_err("zero");
        assert!(e.contains("1-based"), "{e}");
        let many: Vec<u32> = (1..=MAX_TARGETED_CASES as u32 + 1).collect();
        assert!(normalize_cases(&many).is_err());
    }

    #[test]
    fn an_index_past_the_end_is_named() {
        assert!(check_in_range(&[1, 4], 4).is_ok());
        let e = check_in_range(&[1, 9], 4).expect_err("out of range");
        assert!(e.contains("case 9") && e.contains("4 case"), "{e}");
    }

    /// The marker is the report key, so a run that carries it is recognised whatever its status
    /// string says, and a whole run is never mistaken for one.
    #[test]
    fn the_stamp_marks_a_run_as_targeted_and_partial() {
        let s = targeted_stamp(&[3, 7]);
        assert!(is_targeted_run(&s));
        assert_eq!(s["partial"], json!(true));
        assert_eq!(s[PARTIAL_REASON_KEY], json!("cases"));
        assert!(!is_targeted_run(&json!({ "partial": true })));
        assert!(!is_targeted_run(&json!({ CASES_RUN_KEY: null })));
    }
}
