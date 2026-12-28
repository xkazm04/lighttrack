//! LightTrack core: the pure, I/O-free heart of the system.
//!
//! Everything here is shared by every other crate in the workspace — `api`, the three store
//! backends, `runner`, `mcp`, `cli`, `billing`, `responder`, `agent`, `contract` — and by the Rust
//! client SDK, which reuses [`event::LlmEvent`] as its wire type so the payload cannot drift from
//! the API. Here live the normalized event model, the [`pricing::PriceBook`] and cost calculation,
//! per-project [`limits`] evaluation, and the [`score`] / benchmark types. One file per data type;
//! `lib.rs` is the module list and the re-exports, nothing heavier.

pub mod agent_target;
pub mod alert;
pub mod alert_channel;
pub mod alert_sign;
pub mod alias_table;
pub mod bench_target;
pub mod benchmark_matrix;
pub mod calibration;
pub mod calibration_pairs;
pub mod calibration_record;
pub mod calibration_trust;
pub mod candidate;
pub mod case_env;
pub mod case_key;
pub mod case_limits;
pub mod collective;
pub mod customer;
pub mod dataset;
pub mod dataset_lineage;
pub mod device;
pub mod effort;
pub mod endpoint_identity;
pub mod error;
pub mod event;
pub mod forecast;
pub mod forecast_gate;
pub mod gen_spend;
pub mod git_env;
pub mod grounding;
pub mod job;
pub mod job_kinds;
pub mod job_status;
pub mod judge_key;
pub mod judge_trial;
pub mod kappa_interval;
pub mod label;
pub mod label_queue;
pub mod label_session;
pub mod label_split;
pub mod lease;
pub mod limits;
pub mod margin;
pub mod margin_policy;
pub mod margin_sim;
pub mod margin_trend;
pub mod model_id;
pub mod price_row;
pub mod pricing;
pub mod project;
pub mod prompt;
pub mod prompt_canary;
pub mod provider;
pub mod relay;
pub mod relay_verdict;
pub mod revenue;
pub mod rollup;
pub mod rubric;
pub mod rule_baseline;
pub mod schedule;
pub mod score;
pub mod stats;
pub mod time;
pub mod tool_answer;
pub mod tool_call;
pub mod tool_candidate;
pub mod tool_catalog;
pub mod tool_expect;
pub mod tool_report;
pub mod tool_synth;
pub mod trace;
pub mod trace_ref;
pub mod unpriced;
pub mod usage_marker;
pub mod usage_split;
pub mod use_case;
pub mod use_case_evidence;
#[cfg(test)]
mod vocab_check;

#[cfg(any(test, feature = "lab-fixture"))]
pub mod lab_fixture;

// Whole-trace judging and failure modes (M34).
pub mod case_fairness;
pub mod failure_modes;
pub mod failure_modes_check;
pub mod screening;
pub mod trace_screen;
pub mod trace_transcript;

// Track residue (M32): appended as one block.
pub mod case_stats;
pub mod job_replay;
pub mod label_source;
pub mod outcome;
pub mod outcome_compare;
pub mod outcome_derive;
pub mod outcome_policy;
mod outcome_subject;
pub mod outcome_trust;
pub mod replay;
pub mod replay_also;
pub mod replay_fold;
pub mod targeted_run;

#[cfg(any(test, feature = "test-env"))]
pub mod test_env;

pub use alert::{Alert, AlertKind, Delivery, Severity};
pub use alert_channel::{AlertChannel, ChannelKind, DecodedFilters};
pub use alert_sign::{
    derive_key as derive_signing_key, signature_header, verify as verify_signature,
    SIGNATURE_HEADER,
};
pub use alias_table::AliasTable;
pub use bench_target::{
    url_host, BenchTarget, PromptRef, TargetKind, INPUT_PLACEHOLDER, RESOLVED_PROMPT_VERSION,
};
pub use benchmark_matrix::{BenchmarkMatrix, MAX_MATRIX_SUMMARY_BYTES};
pub use calibration::{agreement, degenerate_reason, Agreement, CalibrationItem};
pub use calibration_pairs::{
    pair as pair_for_calibration, PairAnchor, PairSkips, PairSpec, Paired,
};
pub use calibration_record::{
    certifies, effective_bar, CalibrationRecord, JudgeTrust, JudgeTrustVerdict, OutcomeTrust,
};
pub use calibration_trust::{
    trust_blockers, CalibrationEvidence, CalibrationProvenance, Repeatability, MIN_CLASS_N,
    MIN_TRUST_N,
};
pub use case_limits::{CaseLimits, LimitCheck};
pub use collective::{
    bucket_cost, build_digest, build_digest_counted, canon_determinism, digest_sha256,
    hub_url_hash, merge_leaderboard, normalize_hub_url, task_type_from, CollectiveDigest,
    CollectiveEntry, ContributionRecord, ContributionStatus, Coverage, LeaderboardRow,
    ModelAliases, ModelDigestEntry, RowRigor, RunStat, DEFAULT_LOW_CONFIDENCE_CASES,
    DEFAULT_MIN_CASES, DETERMINISM_LEVELS, DIGEST_SCHEMA_VERSION, MIN_SCHEMA_VERSION,
};
pub use customer::{BillingProduct, Customer};
pub use dataset::{Dataset, DatasetItem, Difficulty};
pub use dataset_lineage::{
    input_fingerprint, normalize_input, ImportFilter, ImportSource, ImportSpec, SamplingStrategy,
    MAX_IMPORT_N,
};
pub use device::{capability_matches, Device, DeviceEligibility, RelayAdmission};
pub use effort::{split_effort, Effort};
pub use endpoint_identity::{
    native_routes, resolve as resolve_endpoint, Endpoint, EndpointIdentity, Evidence, Observations,
    SELF_HOSTED_PREFIX,
};
pub use error::LtError;
pub use event::{
    FailureClass, LlmEvent, Operation, Provider, Status, TokenUsage, FAILURE_CLASS_KEY,
    MAX_LATENCY_MS,
};
pub use forecast::{forecast_budget, forecast_margin, BudgetForecast, MarginForecast, Trend};
pub use forecast_gate::{Refusal, FLAT_BAND, MIN_OBSERVED_DAYS, MIN_SPAN_DAYS};
pub use gen_spend::GenerationFacts;
pub use grounding::{ClaimVerdict, GroundingDetail, MAX_CLAIMS_PER_DIM};
pub use job::{
    job_is_terminal, Job, JobCancel, JobFinish, JobKind, JOB_ERROR_CANCEL_ORPHANED,
    JOB_ERROR_PREFIX_FAILURE, JOB_ERROR_WORKER_LOST,
};
pub use job_kinds::{
    validate_payload, BenchRunPayload, CalibratePayload, ContributePayload, DatasetSamplePayload,
    JudgeSpec, ScoreEventsPayload, ScoreTracesPayload,
};
pub use job_status::{finish_refusal, progress_refusal, JobProgress, JobStatus};
pub use judge_key::{canonical_judge_key, split_judge_spec, DEFAULT_JUDGE_PROVIDER};
pub use judge_trial::{
    kappa_at, pairs_digest, ForgePair, ForgeVerdict, HalfKappa, JudgeForgeResult, JudgeTrial,
    JudgeTrialKind,
};
pub use kappa_interval::{Decided, IntervalPair, Strata, TrustInterval};
pub use label::{Label, LabelFilter, LabelSubject, MAX_LABEL_DIMENSIONS, MAX_LABEL_TEXT};
pub use label_session::{
    LabelSession, LabelSessionResult, NextStep, QueueItem, SessionEnd, SessionExcluded,
    SessionStatus,
};
pub use label_split::{half_of, LabelSplit, SplitHalf, SplitUnseal};
pub use lease::{LeaseFence, LeaseHeld};
pub use limits::{
    scope_matches, shed_ticket, CostEvidence, Escalation, LimitAction, LimitMetric, LimitRule,
    LimitScope, LimitStatus, LimitWindow, ScopeDims, Threshold, ThresholdBasis, ThresholdDimension,
    ThresholdKind, DEFAULT_THROTTLE_START,
};
pub use margin::{compute_margin, CostByDimension, MarginDimension, MarginRow};
pub use margin_policy::{
    evaluate_policies, recognized_revenue, MarginPolicy, PolicyAction, PolicyTrigger, RuleChange,
    POLICY_ORIGIN_PREFIX,
};
pub use margin_sim::{compute_margin_simulation, SimAssumptions, SimRow, TokensByDimension};
pub use margin_trend::{
    compute_margin_trend, DailyKeyCost, MarginTrend, MarginTrendPoint, MarginTrendSeries,
};
pub use model_id::{canonicalize, canonicalize_with, judge_family, ModelId};
pub use price_row::{parse_price_date, ModelPriceRow, PriceBookPosture, DEFAULT_PRICE_STALE_DAYS};
pub use pricing::{ModelPrice, PriceBook, PricingMode};
pub use project::{
    decode_scopes, default_scopes, encode_scopes, operate_set_is_valid, ApiKey, Project, Redaction,
    RedactionStamp, Scope, REDACTION_KEY,
};
pub use prompt::{Prompt, PromptVersion};
pub use prompt_canary::{
    CanaryPolicy, LabelChange, DEFAULT_CANARY_LABEL, DEFAULT_PRODUCTION_LABEL, MAX_LABEL_HISTORY,
    REASON_CANARY_REGRESSED, REASON_PROMOTE,
};
pub use provider::{family_of, ProviderFamily, ProviderId, UNKNOWN_PROVIDER};
pub use relay::{
    RelayOutcome, RelayStatus, RelayTask, RELAY_DEFAULT_MAX_ATTEMPTS,
    RELAY_DEFAULT_RETRY_INTERVAL_SECS, RELAY_ERROR_DEVICE_LOST, RELAY_MAX_STALE_RECLAIMS,
};
pub use relay_verdict::{RelayCancel, RelaySettle};
pub use revenue::{RevenueEvent, RevenueKind};
pub use rollup::{Dimension, RollupQuery, RollupRow, Storage, TimeKey, MAX_GROUP_BY};
pub use rubric::{
    credential_shaped_env, DimensionCheck, DimensionKind, Rubric, RubricDimension, ToolCallPart,
    DEFAULT_RUBRIC_THRESHOLD, MAX_RUBRIC_CONTEXT_CHARS,
};
pub use rule_baseline::{
    best_rule_baseline, expected_rules, BaselineRow, BaselineStanding, RuleBaseline,
};
pub use schedule::{Schedule, MIN_INTERVAL_SECS as SCHEDULE_MIN_INTERVAL_SECS};
pub use score::reserved_target_keys_in;
pub use score::{
    judge_verdict_schema, Benchmark, BenchmarkCase, BenchmarkRun, JudgeVerdict, Score, ScoreDetail,
    ScoreDim, ScoreKind, MAX_DIMENSIONS, MAX_NOTES, MAX_REASONINGS_PER_DIM, MAX_REASONING_CHARS,
    RECURRENCE_KEY, REGRESSION_DATASET_KEY, RESERVED_TARGET_KEYS,
};
pub use tool_answer::{judge_view, result_at};
pub use tool_call::{ToolCall, ToolCallSample, ToolCallSpan, ToolCallStats, ToolCallStatus};
pub use tool_candidate::{CandidateCall, CandidateCalls};
pub use tool_catalog::{
    ToolAnnotations, ToolCatalog, ToolDef, ToolEffect, ToolServer, TOOL_CATALOG_SCHEMA,
};
pub use tool_expect::{
    ArgConstraint, ArgOp, ArgRange, CallOrder, ExpectedCall, ExpectedCalls, ExtraPolicy,
};
pub use tool_report::{
    latest_tool_run, tool_report, Reading, ToolEval, ToolReport, ToolReportRow, NO_CALL,
};
pub use tool_synth::{arg_type, known_good, known_good_result, known_good_value, type_default};
pub use trace::{
    normalize_trace_ref, trace_ref_within_bound, Trace, TraceCoverage, TraceDrift, TraceEvidence,
    TraceShape, TraceSpan, TraceSummary, TraceTotals, MAX_TRACE_REF_LEN,
};
pub use trace_ref::TraceRef;
pub use unpriced::{UnpricedLedger, UnpricedRow, UNPRICED_NOTES};
pub use usage_split::SubcountOverflow;
pub use use_case::{UseCase, UseCaseKind, UseCaseStatus};
pub use use_case_evidence::{
    age_days, assess_models, is_stale, ModelAgreement, DEFAULT_EVIDENCE_MAX_AGE_DAYS,
};

// Whole-trace judging and failure modes (M34).
pub use case_fairness::{
    CaseFairness, CaseTrials, FairnessBand, FairnessVerdict, PassRateInterval,
};
pub use failure_modes::{
    FailureMode, FailureTaxonomy, ModeHit, TaxonomyStatus, TraceAnnotation, MAX_FAILURE_MODES,
    MAX_MODE_EXAMPLES,
};
pub use screening::{check_screening, Screener, DEFAULT_RANDOM_SHARE};
pub use trace_screen::{AdmittedBy, TraceScreen, RULES_SCREENER};
pub use trace_transcript::{
    activity, transcript, TraceActivity, TraceTranscript, TranscriptOptions,
};

// Track residue (M32): appended as one block.
pub use case_stats::{
    BenchmarkCaseStats, CaseClass, CaseObservation, CaseStat, CaseStats, CaseStatsRun, ClassCounts,
    Disposition, TargetCell,
};
pub use job_replay::{ReplayRegistration, ReplayRunPayload, MAX_REPLAY_N};
pub use label_source::{
    is_outcome_labeler, labeler_for, valid_policy_name, LabelSource, OUTCOME_LABELER_PREFIX,
};
pub use outcome::{
    Outcome, OutcomeFilter, OutcomeSignalCount, OutcomeSubject, MAX_OUTCOME_TEXT,
    MAX_OUTCOME_VALUE_BYTES, RESERVED_SUBJECT_KIND,
};
pub use outcome_compare::{answer_json, canonical_json, compare, Comparator, CompareOp};
pub use outcome_derive::{
    derive, derived_label, derived_label_id, score_against_reference, Derivation, OutcomeDecision,
};
pub use outcome_policy::{
    OutcomePolicy, PolicyRule, Precedence, SignalMeaning, OUTCOME_POLICY_SCHEMA,
};
pub use replay::{
    AaFloor, ReplayAlso, ReplayArm, ReplayBlock, ReplayCandidate, ReplayFlip, ReplayFlips,
    ReplayJudge, ReplayPaired, ReplayServed, ReplayWindow, Transition, Transitions, REPLAY_CLAIM,
    REPLAY_KEY, SCORED_BY_JUDGE, SCORED_BY_OUTCOME,
};
pub use replay_fold::{
    fold as fold_replay, manifest as replay_manifest, manifest_sha256, ArmVerdict, FlipGroup,
    ReplayCase, ReplayFold,
};
pub use targeted_run::{
    check_in_range, is_targeted_run, normalize_cases, targeted_stamp, CASES_RUN_KEY,
    MAX_TARGETED_CASES, PARTIAL_REASON_CASES, PARTIAL_REASON_KEY,
};

/// Convenience: a fresh UUIDv4 as a `String` (our canonical id form).
pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
