//! What a judged case cost, carried on success **and** on failure.
//!
//! A case that errors has still made billed calls: the samples that parsed before a sibling failed,
//! a repair re-ask that came back empty. Dropping that spend with the error made a flaky judge look
//! cheaper the more it failed. [`Failed`] is the error that keeps it, and [`FailKind`] says *why* the
//! case has no verdict — by type, so a runner never has to read the message to tell a judge that
//! emitted garbage from a gating measurement that never ran.

use crate::parse::Parsed;
use crate::EngineError;

/// Billed usage of the provider calls behind one case. `cost_usd` is `None` when no call reported a
/// price (the caller then prices the tokens from the book), exactly as on the outcomes.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Spend {
    pub cost_usd: Option<f64>,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

impl Spend {
    /// Fold another spend in. The one summing helper for judge accounting.
    pub fn add(&mut self, other: &Spend) {
        if let Some(c) = other.cost_usd {
            self.cost_usd = Some(self.cost_usd.unwrap_or(0.0) + c);
        }
        self.input_tokens += other.input_tokens;
        self.output_tokens += other.output_tokens;
    }

    /// Fold a sample's accounting in, whether or not it parsed.
    pub(crate) fn add_parsed<T>(&mut self, p: &Parsed<T>) {
        self.add(&p.spend());
    }

    pub fn tokens(&self) -> u64 {
        self.input_tokens + self.output_tokens
    }
}

/// Why a case has no verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailKind {
    /// The judge answered, but no sample parsed even after its repair re-ask.
    Unparseable,
    /// A gating (floored) dimension could not be measured, or no dimension was: the case is
    /// *unverified* — neither a pass nor a fabricated fail.
    Unverified,
    /// A call or a local check failed (transport, auth, sandbox refusal, malformed rubric).
    Call,
}

/// A case that produced no verdict, with the spend of the calls it made on the way.
#[derive(Debug)]
pub struct Failed {
    pub error: EngineError,
    pub kind: FailKind,
    pub spend: Spend,
}

impl Failed {
    pub(crate) fn new(error: EngineError, kind: FailKind, spend: Spend) -> Self {
        Failed { error, kind, spend }
    }

    /// Attach the spend of calls that completed before `error`.
    pub(crate) fn with_spend(error: EngineError, spend: Spend) -> Self {
        let kind = kind_of(&error);
        Failed { error, kind, spend }
    }
}

fn kind_of(e: &EngineError) -> FailKind {
    match e {
        EngineError::Parse(_) => FailKind::Unparseable,
        _ => FailKind::Call,
    }
}

/// Anything that fails before a call is made carries no spend.
impl From<EngineError> for Failed {
    fn from(error: EngineError) -> Self {
        Failed::with_spend(error, Spend::default())
    }
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.error)
    }
}

/// Spend-dropping conversion for callers that only want the error (the pre-accounting entry points).
impl From<Failed> for EngineError {
    fn from(f: Failed) -> Self {
        f.error
    }
}
