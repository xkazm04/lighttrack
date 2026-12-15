//! The case-admission lock (D69): a case added because a tool failed in production earns its place
//! by failing on the catalog that had the failure and passing on the one that fixed it.
//!
//! This module holds the record and the rules; `lt-runner spec admit` ([`crate::admit`]) makes the
//! calls and `lt-runner spec check` reads the record back, with no call at all. The record is a
//! `lighttrack-admission/1` line per target in the attempt ledger, written whatever the verdict, so
//! a case admitted on the fifth attempt says so.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::ledger;
use crate::spec::{self, ResolvedSpec};

/// How one catalog's answers went.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Side {
    /// The digest of the catalog's tools.
    pub(crate) catalog: String,
    pub(crate) samples: u32,
    pub(crate) passed: u32,
    /// Calls that gave no answer. A failed call is not a failed answer.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) errored: u32,
    /// The tools each answer called, in order: `"petstore_list_pets"`, `"a, b"`, `"(no call)"`.
    pub(crate) called: Vec<String>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Verdict {
    /// Every pre-fix answer failed and every post-fix answer passed.
    Admitted,
    /// A pre-fix answer passed: the case does not reproduce the failure.
    PassesBefore,
    /// A post-fix answer failed: the fix does not fix it.
    FailsAfter,
    /// A call failed, so one side was not measured.
    Errored,
}

/// The rule for one target. All of a side, not most of it: a case that passes half the time
/// whatever the catalog would otherwise be admitted on luck.
pub(crate) fn verdict(before: &Side, after: &Side) -> Verdict {
    if before.errored + after.errored > 0 || before.samples == 0 || after.samples == 0 {
        Verdict::Errored
    } else if after.passed < after.samples {
        Verdict::FailsAfter
    } else if before.passed > 0 {
        Verdict::PassesBefore
    } else {
        Verdict::Admitted
    }
}

/// The rule for the case: some target admits it, and the fix holds on every target. A target that
/// never had the failure (`passes_before`) is no reason to refuse.
pub(crate) fn admitted(verdicts: &[Verdict]) -> bool {
    let holds = |v: &Verdict| matches!(v, Verdict::Admitted | Verdict::PassesBefore);
    verdicts.contains(&Verdict::Admitted) && verdicts.iter().all(holds)
}

/// One ledger line: one target's two sides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Admission {
    pub(crate) schema: String,
    pub(crate) case: String,
    /// What was tested: the request, the expectation and the rubric.
    pub(crate) case_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) fixes: Option<String>,
    /// The target label.
    pub(crate) target: String,
    pub(crate) before: Side,
    pub(crate) after: Side,
    pub(crate) verdict: Verdict,
    /// Shared by every target of one `spec admit`.
    pub(crate) at: String,
}

pub(crate) fn read(path: &Path) -> Result<Vec<Admission>, String> {
    ledger::lines(path, ledger::ADMISSION)
}

/// How many times `spec admit` was run for this case as it reads now, and the last run's verdicts.
pub(crate) fn history<'a>(
    lines: &'a [Admission],
    case: &str,
    digest: &str,
) -> (usize, Vec<&'a Admission>) {
    let mine: Vec<&Admission> = lines
        .iter()
        .filter(|a| a.case == case && a.case_digest == digest)
        .collect();
    let mut runs: Vec<&str> = mine.iter().map(|a| a.at.as_str()).collect();
    runs.dedup();
    let last = runs.last().copied();
    let latest = mine.into_iter().filter(|a| Some(a.at.as_str()) == last);
    (runs.len(), latest.collect())
}

/// One regression case's standing, as `spec check` reports it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Standing {
    pub(crate) case: String,
    pub(crate) fixes: String,
    pub(crate) admitted: bool,
    pub(crate) why: String,
}

/// Every `fixes:` case of the spec against the ledger's record.
pub(crate) fn standings(s: &ResolvedSpec, lines: &[Admission]) -> Vec<Standing> {
    s.fixes
        .iter()
        .map(|f| {
            let case = s.cases[f.case].id.clone().unwrap_or_default();
            let (tries, latest) = history(lines, &case, &spec::case_digest(s, f.case));
            let verdicts: Vec<Verdict> = latest.iter().map(|a| a.verdict).collect();
            let ok = admitted(&verdicts);
            let why = if ok {
                format!("admitted on try {tries}")
            } else if tries > 0 {
                let each: Vec<String> = latest
                    .iter()
                    .map(|a| format!("{} on {}", word(a.verdict), a.target))
                    .collect();
                format!("last admission failed: {}", each.join(", "))
            } else if lines.iter().any(|a| a.case == case) {
                "the case or the rubric changed since it was admitted".to_string()
            } else {
                "no admission on record (`lt-runner spec admit`)".to_string()
            };
            Standing {
                case,
                fixes: f.what.clone(),
                admitted: ok,
                why,
            }
        })
        .collect()
}

pub(crate) fn word(v: Verdict) -> String {
    json!(v).as_str().unwrap_or_default().to_string()
}

/// `[{case, fixes, admitted, reason}]` for the check's report.
pub(crate) fn block(standings: &[Standing]) -> Value {
    standings
        .iter()
        .map(|s| {
            json!({ "case": s.case, "fixes": s.fixes, "admitted": s.admitted, "reason": s.why })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn side(samples: u32, passed: u32, errored: u32) -> Side {
        Side {
            samples,
            passed,
            errored,
            ..Side::default()
        }
    }

    #[test]
    fn a_target_admits_only_a_clean_break_on_both_sides() {
        let v = |b: Side, a: Side| verdict(&b, &a);
        assert_eq!(v(side(3, 0, 0), side(3, 3, 0)), Verdict::Admitted);
        assert_eq!(v(side(3, 1, 0), side(3, 3, 0)), Verdict::PassesBefore);
        assert_eq!(v(side(3, 0, 0), side(3, 2, 0)), Verdict::FailsAfter);
        // An error on the pre-fix side must not count as the failure the case is meant to catch.
        assert_eq!(v(side(3, 0, 3), side(3, 3, 0)), Verdict::Errored);
        assert_eq!(v(side(0, 0, 0), side(3, 3, 0)), Verdict::Errored);
    }

    #[test]
    fn the_case_needs_one_admitting_target_and_a_fix_that_holds_everywhere() {
        use Verdict::*;
        assert!(admitted(&[Admitted]));
        assert!(admitted(&[PassesBefore, Admitted]));
        assert!(!admitted(&[PassesBefore]), "nobody showed the failure");
        assert!(!admitted(&[Admitted, FailsAfter]));
        assert!(!admitted(&[Admitted, Errored]));
        assert!(!admitted(&[]));
    }

    fn line(case: &str, digest: &str, at: &str, verdict: Verdict) -> Admission {
        Admission {
            schema: ledger::ADMISSION.into(),
            case: case.into(),
            case_digest: digest.into(),
            fixes: None,
            target: "m".into(),
            before: side(3, 0, 0),
            after: side(3, 3, 0),
            verdict,
            at: at.into(),
        }
    }

    #[test]
    fn the_latest_admission_of_the_case_as_it_reads_now_decides() {
        let lines = [
            line("a", "d1", "t1", Verdict::Admitted),
            line("b", "d1", "t2", Verdict::Admitted),
            line("a", "d1", "t3", Verdict::PassesBefore),
            line("a", "d1", "t3", Verdict::FailsAfter),
            line("a", "d2", "t4", Verdict::Admitted),
        ];
        let (tries, latest) = history(&lines, "a", "d1");
        assert_eq!(tries, 2);
        assert_eq!(latest.len(), 2, "both targets of the last run");
        assert!(latest.iter().all(|a| a.at == "t3"));
        assert_eq!(history(&lines, "a", "d3").0, 0);
    }
}
