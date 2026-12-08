//! What a failed call says about the *next* call: one classifier over [`EngineError`], read by the
//! gateway's failover and by the benchmark runner's health filter, so the two cannot disagree about
//! what "the seat is spent" means.
//!
//! Before this existed each consumer re-derived it: the gateway matched variants and re-read `claude
//! -p` stderr against its own phrase list, and the runner collapsed every error into "generation
//! failed" — so a target the matrix could never run (an effort the adapter cannot express, no API
//! key) opened the same breaker as a provider that was down, and printed "the provider was
//! unavailable" for it.

use std::time::Duration;

use crate::EngineError;

/// Why a target's configuration cannot be run at all, as opposed to a call that failed. Typed so no
/// consumer string-matches `Other` to find out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The adapter cannot honestly express the requested reasoning effort for this model.
    EffortUnsupported,
    /// The provider's credential is not configured (an env key is missing).
    MissingCredential,
    /// This build has no generation adapter for the provider.
    NoAdapter,
}

impl Refusal {
    pub fn as_str(self) -> &'static str {
        match self {
            Refusal::EffortUnsupported => "effort_unsupported",
            Refusal::MissingCredential => "missing_credential",
            Refusal::NoAdapter => "no_adapter",
        }
    }
}

/// What a failure means for the next attempt.
#[derive(Debug, Clone, PartialEq)]
pub enum FailureClass {
    /// This target's configuration cannot run, and will not on a retry or on the next case. Says
    /// nothing about the provider's health; another target may well run.
    Refused(Refusal),
    /// The seat or quota is spent (usage limit, rate limit that outlived the retry ladder, a
    /// logged-out CLI). `wait` is the delay the provider *stated*, when it stated one.
    Exhausted { wait: Option<Duration> },
    /// This call failed for a reason another call or seat may not share (5xx, timeout, a crashed
    /// child). Evidence of ill-health when it repeats.
    Transient,
    /// The request or its answer is the problem (a rejected schema, an unparseable envelope, an
    /// unrelated refusal such as tools on a single-prompt provider). Another seat would fail the
    /// same way.
    Terminal,
}

/// Phrases a CLI prints when the seat, not the call, is the problem. `claude -p` exits non-zero
/// with prose rather than a typed status, and Codex reports quota the same way, so this is the one
/// place a string is read. `rate limit` is last on purpose: it clears in seconds, where the first
/// five name a spent quota or a logged-out seat (see [`names_spent_quota`]).
const SEAT_PHRASES: [&str; 6] = [
    "usage limit",
    "limit reached",
    "out of extra usage",
    "not logged in",
    "please run /login",
    "rate limit",
];

/// Whether CLI text says the seat is unusable for this call, including a plain rate limit.
pub fn names_spent_seat(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    SEAT_PHRASES.iter().any(|p| lower.contains(p))
}

/// Whether CLI text says a quota is spent or the seat is logged out: the subset of
/// [`names_spent_seat`] that waiting a few hundred milliseconds cannot fix, so it must not be
/// retried as a transient failure.
pub fn names_spent_quota(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    SEAT_PHRASES[..5].iter().any(|p| lower.contains(p))
}

impl EngineError {
    /// This failure's class. The single classifier; see the module docs.
    pub fn class(&self) -> FailureClass {
        match self {
            EngineError::RetriesExhausted { last, .. } => last.class(),
            EngineError::Refused { kind, .. } => FailureClass::Refused(*kind),
            EngineError::RateLimited { retry_after, .. } => {
                FailureClass::Exhausted { wait: *retry_after }
            }
            EngineError::OverBudgetWait { asked_secs, .. } => FailureClass::Exhausted {
                wait: Some(Duration::from_secs_f64(asked_secs.max(1.0))),
            },
            EngineError::SeatExhausted { .. } | EngineError::Auth { .. } => {
                FailureClass::Exhausted { wait: None }
            }
            EngineError::NonZero { stderr, .. } if names_spent_seat(stderr) => {
                FailureClass::Exhausted { wait: None }
            }
            EngineError::NonZero { .. }
            | EngineError::ServerError { .. }
            | EngineError::Timeout { .. }
            | EngineError::Http { .. }
            | EngineError::EmptyCompletion { .. }
            | EngineError::Spawn { .. } => FailureClass::Transient,
            EngineError::MaybeApplied { .. }
            | EngineError::BadRequest { .. }
            | EngineError::Truncated { .. }
            | EngineError::Posture(_)
            | EngineError::Parse(_)
            | EngineError::Json(_)
            | EngineError::Other(_) => FailureClass::Terminal,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nz(stderr: &str) -> EngineError {
        EngineError::NonZero {
            code: 1,
            stderr: stderr.into(),
        }
    }

    #[test]
    fn a_refusal_is_its_own_class_and_names_its_kind() {
        let e = EngineError::Refused {
            kind: Refusal::MissingCredential,
            detail: "no OpenAI API key".into(),
        };
        assert_eq!(e.class(), FailureClass::Refused(Refusal::MissingCredential));
        assert_eq!(e.to_string(), "no OpenAI API key");
    }

    #[test]
    fn an_unrelated_other_stays_terminal() {
        // A tool-contract refusal is `Other`: it must keep stopping a failover chain.
        let e = EngineError::Other("the adapter does not pass tools through".into());
        assert_eq!(e.class(), FailureClass::Terminal);
    }

    #[test]
    fn exhaustion_carries_the_wait_the_provider_stated() {
        let wait = Duration::from_secs(42);
        let e = EngineError::RateLimited {
            who: "x".into(),
            retry_after: Some(wait),
        };
        assert_eq!(e.class(), FailureClass::Exhausted { wait: Some(wait) });
        let e = EngineError::OverBudgetWait {
            who: "x".into(),
            asked_secs: 300.0,
            remaining_secs: 5.0,
            attempts: 1,
        };
        assert_eq!(
            e.class(),
            FailureClass::Exhausted {
                wait: Some(Duration::from_secs(300))
            }
        );
    }

    #[test]
    fn a_spent_seat_is_read_out_of_cli_text_in_one_place() {
        for msg in [
            "Claude AI usage limit reached|1700000000",
            "5-hour limit reached",
            "You're out of extra usage",
            "Not logged in · Please run /login",
            "rate limit exceeded",
        ] {
            assert_eq!(
                nz(msg).class(),
                FailureClass::Exhausted { wait: None },
                "{msg}"
            );
        }
        assert_eq!(nz("segfault").class(), FailureClass::Transient);
        assert!(names_spent_quota("You've hit your usage limit."));
        assert!(!names_spent_quota("rate limit exceeded"));
    }

    #[test]
    fn a_possibly_applied_edit_is_terminal_whatever_killed_it() {
        // The gateway maps Terminal to "stop the chain, do not retry", which is the right verdict
        // for a run whose side effects may already exist; it needs no change to read this.
        for cause in [
            EngineError::Timeout { who: "x".into() },
            nz("segfault"),
            nz("usage limit reached"),
        ] {
            let e = EngineError::MaybeApplied {
                cause: Box::new(cause),
            };
            assert_eq!(e.class(), FailureClass::Terminal, "{e}");
            assert!(e.to_string().contains("MAY have been applied"), "{e}");
        }
    }

    #[test]
    fn ill_health_is_transient_and_a_bad_request_is_terminal() {
        let t = EngineError::Timeout { who: "x".into() };
        assert_eq!(t.class(), FailureClass::Transient);
        let b = EngineError::BadRequest {
            who: "x".into(),
            status: 400,
            body: "schema".into(),
        };
        assert_eq!(b.class(), FailureClass::Terminal);
    }
}
