//! The scoring/generation engine: drive `claude -p` and provider APIs (Gemini/OpenAI) to generate
//! candidate outputs and to judge them (LLM-as-judge). No HTTP-server concerns live here.
//!
//! Layout:
//! - [`prompts`]  — judge/eval/rubric prompt + schema builders (re-exported).
//! - [`invocation`] — the **one** headless-Claude seam: posture, spawn, envelope, probe, resolve.
//! - `providers`  — [`generate`] across `anthropic` / `google` / `openai` (schema-enforced + retried).
//! - [`chat`]     — a conversation (+ tools) as a generation input, and [`generate_chat`] over it.
//! - `parse`      — JSON extraction + the one-shot repair re-ask around a single judge sample.
//! - `fence`      — per-call nonce delimiters around untrusted content (judge-prompt injection defense).
//! - `anthropic_api` — the bare Messages API judge path (used when `ANTHROPIC_API_KEY` is set).
//! - [`codex`]    — the Codex CLI (`codex exec`): GPT models on a ChatGPT seat, isolated and read-only.
//! - [`http_target`] — generation from an operator-owned HTTP endpoint (a RAG pipeline, an agent).
//! - [`endpoint_probe`] — what is answering at a re-pointed OpenAI-compatible base, before a run
//!   is attributed to a provider.
//! - `family`     — coarse model families, for the self-preference bias control.
//! - `retry`      — bounded exponential backoff for transient (429/5xx/timeout) provider failures.
//! - `scorers`   — deterministic (non-LLM) rubric dimensions: exact/regex/numeric/json_valid/contains.
//! - `judge`      — [`run_rubric_judge`], [`run_rubric_judge_with_evidence`] (the `grounding`
//!   kind), [`run_text`], [`parse_judge_spec`].
//! - `structured` — one fenced question with a caller-defined answer shape, on the judge's path (M34).
//! - `trace_screen` — the cheap look at a whole trace that decides whether the judge reads it.
//! - `judge::freeform` — the **freeform** contract ([`FreeformContract`]): criteria text with an
//!   identity and a locally-computed pass threshold, plus [`run_freeform_judge`]. The counterpart to
//!   the structured rubric, and the path `score` / `bench` simple / `calibrate` take.

mod anthropic_api;
mod anthropic_tools;
mod candidate;
pub mod chat;
pub mod codex;
pub mod endpoint_probe;
mod failure;
mod family;
mod fence;
pub mod http_target;
pub mod invocation;
mod judge;
mod pairwise;
mod parse;
mod pool;
mod prompts;
mod providers;
mod retry;
pub mod sandbox;
mod scorers;
mod structured;
pub mod tool_render;
mod tool_support;

// Whole-trace judging (M34).
mod trace_screen;
pub use trace_screen::{build_screen_prompt, run_trace_screen_accounted, ScreenOutcome};

pub use tool_support::{check_tool_contract, refuse_tools_on, supports_tools, tools_ready};

use lighttrack_core::JudgeVerdict;
use thiserror::Error;

pub use candidate::{generate_candidate, generate_candidate_with_tools, with_candidate_ceiling};
pub use chat::{ChatOutcome, ChatRequest, ChatRole, ChatTurn};
pub use endpoint_probe::{probe_openai_base, OPENAI_BASE_ENV};
pub use failure::{
    names_spent_quota, names_spent_seat, names_unsupported_model, FailureClass, Refusal,
};
pub use family::{model_family, same_family};
pub use http_target::{generate_http, HttpTargetRequest, HttpTargetResponse, HttpTargetUsage};
pub use invocation::{
    probe, resolve_claude_bin, run as run_claude, ClaudeBin, Invocation, Mode, Probe, RawOutcome,
    READONLY_BASE_TOOLS,
};
pub use judge::batch::{run_rubric_batch, run_rubric_batch_accounted, BatchCase};
pub use judge::freeform::{
    run_freeform_judge, run_freeform_judge_accounted, run_judge, FreeformContract, FreeformOutcome,
    DEFAULT_FREEFORM_THRESHOLD,
};
pub use judge::spend::{FailKind, Failed, Spend};
pub use judge::{
    parse_judge_spec, run_rubric_judge, run_rubric_judge_accounted, run_rubric_judge_with_evidence,
    run_text,
};
pub use pairwise::{
    run_pairwise, run_pairwise_accounted, PairwiseOutcome, PairwiseVerdict, PairwiseWinner,
};
pub use prompts::{
    build_eval_prompt, build_freeform_prompt, build_pairwise_prompt, build_rubric_prompt,
    build_rubric_schema, Prompt,
};
pub use providers::{
    generate, generate_chat, generate_deterministic, seat_metered, wire_output_ceiling, Metering,
    Routing,
};
pub use sandbox::{
    rubric_with_case_env, run_exec, ContreeCli, DockerCli, ExecOutcome, ExecVerdict, SandboxJob,
    SandboxRunner,
};
pub use scorers::needs_sandbox;
/// The `tool_call` kind's matcher and part scores, for callers that score tool calls offline (the
/// runner's mutation check and its `tools` report block) with the exact rule a run uses.
pub use scorers::tool_call::{
    matching as match_tool_calls, satisfied as arg_satisfied, score as score_tool_call,
    Matching as ToolCallMatching, PartScore as ToolCallPartScore,
};

// Whole-trace judging and failure modes (M34).
pub use structured::{build_fenced_prompt, run_structured_accounted, StructuredAnswer};

/// Errors from the scoring engine. Transport failures carry a typed classification (not string
/// matches) so [`retry`](crate::retry) can retry only the transient ones and the judge can tell an
/// empty completion apart from output that failed to parse.
#[derive(Debug, Error)]
pub enum EngineError {
    #[error("failed to spawn '{bin}': {source}")]
    Spawn { bin: String, source: std::io::Error },
    #[error("claude exited with status {code}: {stderr}")]
    NonZero { code: i32, stderr: String },
    /// HTTP 429 — retryable. `retry_after` is the delay the provider *stated* on the response, when
    /// it stated one: a schedule that outranks our computed ladder, carried on the typed error
    /// because [`with_retry`](crate::retry) never sees the response itself.
    #[error("{who} rate-limited (HTTP 429)")]
    RateLimited {
        who: String,
        retry_after: Option<std::time::Duration>,
    },
    /// The provider stated a wait longer than what remained of the call's wall-clock budget, so the
    /// ladder **ended** instead of the wait being shortened. Its own terminal state, never folded
    /// into exhaustion: the budget was not spent, it was found insufficient in advance — and
    /// `asked_secs` (the wait that did not fit) is the only evidence an operator has for whether the
    /// budget is set correctly. Retrying earlier than the provider asked is the one move politeness
    /// must never make.
    #[error(
        "{who} asked us to wait {asked_secs:.1}s but only {remaining_secs:.1}s of the call budget \
         remained; ended the ladder after {attempts} attempt(s) rather than retrying early"
    )]
    OverBudgetWait {
        who: String,
        asked_secs: f64,
        remaining_secs: f64,
        attempts: u32,
    },
    /// The seat's quota is spent or the seat is logged out, as the provider's CLI said in prose.
    /// Not retryable: a usage limit does not clear in the retry ladder's few hundred milliseconds,
    /// and the two further attempts the old `RateLimited` mapping bought were paid failures.
    #[error("{who} seat exhausted: {detail}")]
    SeatExhausted { who: String, detail: String },
    /// This target's configuration cannot be run at all — see [`Refusal`]. Raised before any paid
    /// call, not retryable, and not evidence about the provider's health.
    #[error("{detail}")]
    Refused { kind: Refusal, detail: String },
    /// HTTP 5xx — retryable.
    #[error("{who} server error (HTTP {status})")]
    ServerError { who: String, status: u16 },
    /// Connect/read timeout — retryable.
    #[error("{who} request timed out")]
    Timeout { who: String },
    /// HTTP 4xx other than 429/401/403 — often a rejected JSON schema; triggers the schema-less
    /// prose fallback in [`generate`](crate::generate).
    #[error("{who} rejected the request (HTTP {status}): {body}")]
    BadRequest {
        who: String,
        status: u16,
        body: String,
    },
    /// HTTP 401/403 — a credentials problem; not retryable.
    #[error("{who} authentication failed (HTTP {status})")]
    Auth { who: String, status: u16 },
    /// The provider returned no completion text (distinct from unparseable output). This is a
    /// **normal** stop that said nothing — never conflate it with [`EngineError::Truncated`], an
    /// **abnormal** stop that never got the chance to say anything (or to finish saying it).
    #[error("{who} returned an empty completion")]
    EmptyCompletion { who: String },
    /// The completion was cut off by the token cap before the model reached a normal stop — a fact
    /// about the caller's cap, not about the model's competence. Read from the provider's own stop
    /// condition (`stop_reason: "max_tokens"` / `finish_reason: "length"` / `finishReason:
    /// "MAX_TOKENS"`) *before* the payload is interpreted, so a truncated body is never salvaged
    /// into a fragment and blamed on the model for failing to answer, and a truncated *empty* body
    /// is never folded into [`EngineError::EmptyCompletion`]'s "stopped normally, said nothing".
    ///
    /// `cap` is the token ceiling that applied, read back from the provider's own usage accounting
    /// (the completion is cut at exactly that many tokens, by construction). `reasoning_tokens`,
    /// where the provider reports reasoning separately from the answer (OpenAI's
    /// `completion_tokens_details.reasoning_tokens`, Gemini's `thoughtsTokenCount`), is the number
    /// that tells "raise the cap" apart from "this model spends the whole budget thinking and never
    /// gets to the answer" — `None` when the provider does not separate the two (e.g. the bare
    /// Anthropic Messages API, whose `usage` has no such split).
    #[error(
        "{who} completion hit its {cap}-token cap before finishing{}",
        reasoning_tokens
            .map(|r| format!(
                " ({r} of those tokens went to reasoning, not to the answer)"
            ))
            .unwrap_or_default()
    )]
    Truncated {
        who: String,
        cap: u64,
        reasoning_tokens: Option<u64>,
    },
    /// The retry ladder re-asked a transient failure and the **last** attempt failed too (or the
    /// ladder ran out of clock). Wraps that last error so the count survives; it classifies exactly
    /// as the wrapped error does (see [`EngineError::class`]) and `Display`s as it, plus the count.
    #[error("{last} (after {attempts} attempt(s))")]
    RetriesExhausted {
        last: Box<EngineError>,
        attempts: u32,
    },
    /// An [`Mode::Edit`](crate::invocation::Mode) run failed or was killed after the child started,
    /// so the workspace may already hold some of its edits. Wraps what actually went wrong, but is
    /// **not** the wrapped error's class: a timeout is `Transient` for a completion and would be
    /// re-run blindly, and re-running an edit on a half-edited tree compounds the damage. Classifies
    /// [`Terminal`](failure::FailureClass::Terminal) — never retried, never failed over — and says
    /// so in its message.
    #[error("edit run did not finish cleanly; its side effects MAY have been applied to the workspace: {cause}")]
    MaybeApplied { cause: Box<EngineError> },
    /// A non-transient transport error (DNS, TLS, malformed response, …).
    #[error("{who} request failed: {detail}")]
    Http { who: String, detail: String },
    /// The caller asked for a combination of mode, tools, workspace and permission mode that
    /// contradicts itself. Raised **before** a child is spawned — no money is spent on it.
    #[error("invalid claude invocation posture: {0}")]
    Posture(String),
    #[error("could not parse judge output: {0}")]
    Parse(String),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, EngineError>;

/// How reproducible a call actually was — stamped on every outcome so a run's determinism is a
/// recorded fact rather than an assumption about the provider.
///
/// A verdict is a measurement, so agreement between self-consistency samples should signal a
/// genuinely ambiguous case, not sampling noise. Whether that holds depends on which knobs the
/// provider exposes, so we record what we got instead of claiming what we wanted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Determinism {
    /// **Every** sampling control the provider exposes was pinned, including a fixed seed —
    /// re-running reproduces the output by contract. OpenAI and Gemini (`temperature: 0`
    /// + [`PINNED_SEED`](crate::PINNED_SEED)).
    Exact,
    /// Reproducibility is convention, not contract: the path exposed no seed (the Anthropic
    /// Messages API has none — `temperature: 0` is its whole sampling surface), exposed no sampling
    /// knobs at all (the `claude -p` CLI), or rejected the ones we asked for and we retried without
    /// them. Agreement on such a run partly measures sampling noise.
    BestEffort,
    /// **Deliberately** unpinned: the caller asked for several draws of the same call (candidate
    /// self-consistency, `--gen-samples > 1`), where variation is the measurement rather than a
    /// defect. Pinning here would collapse every draw onto one output and silently delete the
    /// feature — so we sample and say so. Weaker than `BestEffort`: re-running is *known* not to
    /// reproduce.
    Sampled,
}

impl Determinism {
    pub fn as_str(self) -> &'static str {
        match self {
            Determinism::Exact => "exact",
            Determinism::BestEffort => "best-effort",
            Determinism::Sampled => "sampled",
        }
    }

    /// Rank, strongest first — the ordering `weakest` folds over.
    fn rank(self) -> u8 {
        match self {
            Determinism::Exact => 2,
            Determinism::BestEffort => 1,
            Determinism::Sampled => 0,
        }
    }

    /// The weaker of two stamps — a run is only as deterministic as its least deterministic call.
    pub fn weakest(self, other: Determinism) -> Determinism {
        if self.rank() <= other.rank() {
            self
        } else {
            other
        }
    }
}

impl std::fmt::Display for Determinism {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How to invoke the engine (provider+model are passed per call; this holds the Claude CLI config).
#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub claude_bin: String,
    pub model: String,
    /// Pass `--bare` to skip auto-loading hooks/skills/MCP/CLAUDE.md. Avoids re-caching ~40k tokens
    /// per call, but bypasses subscription OAuth, so it requires `ANTHROPIC_API_KEY` in the env.
    pub bare: bool,
    /// The sandbox `exec` rubric dimensions run in, when this deployment has one.
    ///
    /// It lives on the config rather than on every judge signature because it is run-scoped, exactly
    /// like `claude_bin`: one runner, decided once by the operator. `None` means exec dimensions are
    /// refused by name (see [`crate::scorers`]) rather than skipped.
    ///
    /// Behind an `Arc<dyn _>` so the choice of isolation vendor — the least durable part of this
    /// design — is a value rather than a type parameter threaded through every judge signature.
    pub sandbox: Option<std::sync::Arc<dyn crate::sandbox::SandboxRunner>>,
}

impl EngineConfig {
    /// The invocation seam's view of this config: where the CLI is.
    pub fn claude(&self) -> crate::invocation::ClaudeBin {
        crate::invocation::ClaudeBin::new(self.claude_bin.clone())
    }
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            claude_bin: "claude".to_string(),
            model: "haiku".to_string(),
            bare: false,
            sandbox: None,
        }
    }
}

/// The result of one judge call.
#[derive(Debug, Clone)]
pub struct JudgeOutcome {
    pub verdict: JudgeVerdict,
    pub cost_usd: Option<f64>,
    pub model: String,
    pub session_id: Option<String>,
    pub latency_ms: Option<u64>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    /// Content under evaluation imitated a prompt boundary and was neutralized before the judge saw
    /// it (see [`fence`]). Not a verdict on the content — a signal that this case tried to talk to
    /// the judge, worth surfacing next to the score it produced.
    pub injection_suspected: bool,
    /// Whether this verdict is reproducible by contract or only by convention.
    pub determinism: Determinism,
}

/// The result of a free-form text call (e.g. LLM-based anonymization / healing).
#[derive(Debug, Clone)]
pub struct TextOutcome {
    pub text: String,
    pub cost_usd: Option<f64>,
    pub model: String,
    pub latency_ms: Option<u64>,
}

/// One dimension's aggregated score within a rubric judgement.
#[derive(Debug, Clone)]
pub struct DimScore {
    pub key: String,
    pub score: f64,
    /// The judge's reasoning for this dimension, **one entry per sample that parsed**, in sample
    /// order. Every sample is kept: a k-sample run bills k sets of reasoning tokens, and keeping
    /// only the first made samples 2..k pure waste.
    pub reasonings: Vec<String>,
    pub weight: f64,
    /// The rubric's gating floor for this dimension, when it has one.
    pub floor: Option<f64>,
    /// `score` fell below `floor` — the reason a passing overall can still fail. Never set on a
    /// voided dimension: a measurement that did not happen cannot breach a floor.
    pub floor_hit: bool,
    /// **Voided**: an `exec` dimension whose sandbox was unavailable (see [`crate::sandbox`]). It is
    /// excluded from the weighted overall entirely — numerator *and* denominator — so the remaining
    /// dimensions keep their relative weights instead of being silently re-based. `score` is 0.0 as
    /// a placeholder and means nothing; read this flag before reading it.
    pub voided: bool,
    /// **Skipped**: a model-judged dimension never asked because a deterministic floor already
    /// failed the case (see `RubricOutcome::screened`). Always also `voided` — it carries no score
    /// and leaves the overall — but distinct from an outage: nothing went wrong, nothing was spent.
    pub skipped: bool,
    /// **Not applicable**: an `allow_na` dimension every parsed sample answered N/A. Always also
    /// `voided` (out of the overall, weights renormalised) but neither an outage nor a skip — the
    /// judge looked and found nothing to measure.
    pub not_applicable: bool,
    /// `grounding` only: the per-claim verdicts, counters and instrument pin behind `score`.
    pub grounding: Option<lighttrack_core::GroundingDetail>,
}

impl DimScore {
    /// The representative (first-sample) reasoning, for callers that want one line.
    pub fn reasoning(&self) -> &str {
        self.reasonings.first().map(String::as_str).unwrap_or("")
    }
}

/// The result of judging one case against a rubric (possibly averaged over k samples).
#[derive(Debug, Clone)]
pub struct RubricOutcome {
    pub dimensions: Vec<DimScore>,
    pub overall: f64,
    pub pass: bool,
    pub cost_usd: Option<f64>,
    pub latency_ms: Option<u64>,
    pub tokens: Option<u64>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    /// The judge model, or `"deterministic"` when the rubric needed no model call at all.
    pub model: String,
    /// Judge samples requested (`0` for an all-deterministic rubric — nothing was sampled).
    pub samples: u32,
    /// How many of the requested `samples` produced a usable verdict (`samples - parse_failures`).
    pub samples_parsed: u32,
    /// Cross-sample agreement on the overall score (1.0 = identical; lower = judge disagreed).
    /// Measured over the **LLM dimensions only**: a deterministic dimension is scored once and is
    /// exactly reproducible, so including it would inflate a number that is meant to describe the
    /// judge model's stability. An all-deterministic rubric reports `1.0` over zero samples.
    pub agreement: f64,
    /// How many of the `samples` judge responses were unparseable (no JSON, truncated/invalid JSON,
    /// or a dimension whose score was missing/non-numeric) and so were dropped from the means rather
    /// than scored 0.0. If *every* sample fails, the judge returns [`EngineError::Parse`] instead of
    /// emitting a phantom zero. Surfaced as an audit trail for self-consistency runs.
    pub parse_failures: u32,
    /// The judged content (input/reference/output, or model text echoed on a repair re-ask) imitated
    /// a prompt boundary and was neutralized. See [`JudgeOutcome::injection_suspected`].
    pub injection_suspected: bool,
    /// The weakest determinism stamp across this case's samples (including repair re-asks).
    pub determinism: Determinism,
    /// How many cases shared the provider call that produced this verdict. `None` = judged alone.
    ///
    /// This is a **methodology stamp, not a statistic**. A judge that saw N cases at once may have
    /// anchored on them, so a batched score is not interchangeable with an unbatched one and the two
    /// must not be compared as if the difference were quality. It also qualifies the money: with
    /// `Some(n)`, `cost_usd` and the token counts are this case's *share* of one indivisible call,
    /// not a measurement of it, while `latency_ms` is the whole batch's wall clock.
    pub batch_size: Option<u32>,
    /// **Screened**: the key of the deterministic gating dimension whose floor breach failed this
    /// case before any model was called. Every model-judged dimension is then `skipped`, `pass` is
    /// `false`, and `overall` is the weighted mean over the deterministic dimensions only — the
    /// ones that were measured — never a blend with a score nobody asked for. `None` = judged normally.
    pub screened: Option<String>,
}

/// Whether the structured-output constraint the caller asked for actually reached the model.
///
/// A schema is a *guarantee about syntax*, and like [`Determinism`] it can silently degrade: a
/// provider that rejects the schema is retried schema-less so a strict-schema model never hard-fails
/// a run. Before this field existed that degradation was reported on stderr only, so a caller
/// holding a [`GenOutcome`] could not tell an enforced result from a prose fallback and would parse
/// the second believing the first. Report the weaker guarantee as a *value*, the way determinism is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaEnforcement {
    /// A schema was sent and the provider accepted it — syntax is enforced by the provider.
    Enforced,
    /// A schema was sent and accepted, but only **after the adapter weakened it**: Gemini's
    /// `responseSchema` has no `additionalProperties`, so the key is stripped and the provider
    /// enforces a looser shape than the caller declared. Syntax is enforced; the stricter clauses
    /// are not.
    Partial,
    /// A schema was requested but **shed**: the provider rejected it (4xx) and the call was retried
    /// without it. The output is prose that merely *looks* structured; parse it defensively.
    Shed,
    /// No schema was requested by the caller. Not a degradation.
    NotRequested,
}

impl SchemaEnforcement {
    pub fn as_str(self) -> &'static str {
        match self {
            SchemaEnforcement::Enforced => "enforced",
            SchemaEnforcement::Partial => "partial",
            SchemaEnforcement::Shed => "shed",
            SchemaEnforcement::NotRequested => "not-requested",
        }
    }

    /// The weaker of two guarantees, for folding a run's calls into one stamp. `NotRequested` is
    /// not a degradation, so it yields to any call that did ask: `Shed < Partial < Enforced`, and a
    /// fold over calls that never asked stays `NotRequested`.
    pub fn weakest(self, other: SchemaEnforcement) -> SchemaEnforcement {
        fn rank(s: SchemaEnforcement) -> u8 {
            match s {
                SchemaEnforcement::Shed => 0,
                SchemaEnforcement::Partial => 1,
                SchemaEnforcement::Enforced => 2,
                SchemaEnforcement::NotRequested => 3,
            }
        }
        if rank(self) <= rank(other) {
            self
        } else {
            other
        }
    }
}

/// The result of generating one candidate output from a target.
#[derive(Debug, Clone)]
pub struct GenOutcome {
    pub output: String,
    pub cost_usd: Option<f64>,
    pub model: String,
    pub latency_ms: Option<u64>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    /// Tokens spent on hidden reasoning, where the provider reports them apart from the answer
    /// (OpenAI `completion_tokens_details.reasoning_tokens`, Gemini `thoughtsTokenCount`, OpenRouter's
    /// normalized usage). Already **inside** `output_tokens` — informational, never added to it.
    ///
    /// `None` is an honest gap, not zero: the Anthropic Messages API and `claude -p` report no
    /// split, and an HTTP target is a black box. A caller measuring how hard a model thought falls
    /// back to `output_tokens` there and says that it did.
    pub reasoning_tokens: Option<u64>,
    /// How reproducible this call was — see [`Determinism`]. Candidate *generation* is judged, so
    /// it is pinned like the judge is ([`generate_deterministic`]) whenever the caller wants one
    /// candidate per case; a plain [`generate`] reports `BestEffort` (or `Sampled`, when the caller
    /// is deliberately drawing several candidates).
    pub determinism: Determinism,
    /// Whether the caller's structured-output constraint actually reached the model — see
    /// [`SchemaEnforcement`]. `Shed` means a schema was asked for and dropped after a provider
    /// rejection, so the output is unconstrained prose.
    pub schema: SchemaEnforcement,
    /// How many provider attempts this outcome cost: `1` for a first-try success, more when the
    /// transient-failure ladder ([`retry`](crate::retry)) re-asked. The money and latency on this
    /// outcome are the *successful* attempt's; this is the only record that others preceded it.
    /// Adapters stamp `1`; the retry wrapper overwrites it with the real count.
    pub attempts: u32,
}
