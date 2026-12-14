//! Keeping the judged answer on its score (`ScoreDetail.candidate`), so a reader of a run sees what
//! the target said and not only the verdict on it.
//!
//! Only a path that GENERATED the answer attaches one. A mode that judges an output already stored
//! on the benchmark (simple / rubric mode over `dataset[i].output`) leaves it absent: the text is
//! on the case, and a second capped copy per run would only drift from it. A pairwise game judges
//! two answers against each other and `candidate` holds one, so a game leaves it absent rather than
//! show half of what was weighed.

use lighttrack_core::candidate::Candidate;
use lighttrack_core::ScoreDetail;

/// Attach `answer` (capped at `MAX_CANDIDATE_CHARS`) unless the operator opted out with
/// `--no-store-answers`. Opted out, or with nothing generated, the key stays absent — never an
/// empty string, which would read as "the model said nothing".
pub(crate) fn attach(detail: &mut ScoreDetail, answer: Option<&str>, store: bool) {
    detail.candidate = match (store, answer) {
        (true, Some(text)) => Some(Candidate::capped(text)),
        _ => None,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use lighttrack_core::candidate::MAX_CANDIDATE_CHARS;

    #[test]
    fn the_answer_is_stored_by_default() {
        let mut d = ScoreDetail::default();
        attach(&mut d, Some("{\"kind\":\"bug\"}"), true);
        let v = serde_json::to_value(&d).unwrap();
        assert_eq!(
            v["candidate"],
            serde_json::json!({"text": "{\"kind\":\"bug\"}"})
        );
    }

    /// The flag is an opt-OUT: a bench invocation that says nothing stores answers.
    #[test]
    fn bench_stores_answers_unless_told_not_to() {
        use crate::cli::{Cli, Cmd};
        use clap::Parser;
        let opted_out = |args: &[&str]| match Cli::parse_from(args).cmd {
            Cmd::Bench {
                no_store_answers, ..
            } => no_store_answers,
            _ => unreachable!("parsed a bench command"),
        };
        assert!(!opted_out(&["lt-runner", "bench", "--benchmark", "b"]));
        assert!(opted_out(&[
            "lt-runner",
            "bench",
            "--benchmark",
            "b",
            "--no-store-answers"
        ]));
    }

    #[test]
    fn opting_out_omits_the_key_entirely() {
        let mut d = ScoreDetail::default();
        attach(&mut d, Some("secret-ish answer"), false);
        assert!(d.candidate.is_none());
        let v = serde_json::to_value(&d).unwrap();
        assert!(v.get("candidate").is_none(), "omitted, not null: {v}");
    }

    #[test]
    fn nothing_generated_stores_nothing() {
        let mut d = ScoreDetail::default();
        attach(&mut d, None, true);
        assert!(serde_json::to_value(&d).unwrap().get("candidate").is_none());
    }

    #[test]
    fn a_long_answer_is_capped_and_marked_truncated() {
        let mut d = ScoreDetail::default();
        let long = "ab".repeat(MAX_CANDIDATE_CHARS);
        attach(&mut d, Some(&long), true);
        let c = d.candidate.clone().expect("stored");
        assert!(c.truncated);
        assert_eq!(c.text.chars().count(), MAX_CANDIDATE_CHARS);
        let v = serde_json::to_value(&d).unwrap();
        assert_eq!(v["candidate"]["truncated"], true);
    }
}
