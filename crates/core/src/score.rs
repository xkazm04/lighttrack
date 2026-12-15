use crate::time::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The structured verdict an LLM judge returns. Used as the `--json-schema` for `claude -p`
/// (lands in the `structured_output` field of the JSON envelope).
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct JudgeVerdict {
    pub score: f64,
    #[serde(default = "one")]
    pub max: f64,
    #[serde(default)]
    pub pass: bool,
    #[serde(default)]
    pub reasoning: String,
}

fn one() -> f64 {
    1.0
}

/// JSON Schema for [`JudgeVerdict`], to pass to `claude -p --json-schema`.
pub fn judge_verdict_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "score":     { "type": "number", "description": "rubric score for this output" },
            "max":       { "type": "number", "description": "upper bound of the scale" },
            "pass":      { "type": "boolean", "description": "whether the output meets the bar" },
            "reasoning": { "type": "string", "description": "concise justification" }
        },
        "required": ["score", "max", "pass", "reasoning"],
        "additionalProperties": false
    })
}

/// Storage bounds for [`ScoreDetail`]. A score row is hot (listed, joined, alerted on), so the
/// provenance it carries is capped rather than unbounded: at most [`MAX_REASONING_CHARS`] per
/// reasoning string, [`MAX_REASONINGS_PER_DIM`] retained per dimension (the first k samples, in
/// sample order), [`MAX_DIMENSIONS`] dimensions and [`MAX_NOTES`] notes. Truncated strings end in `…`
/// so a reader can tell. Worst case ≈ 32 × 8 × 600 B ≈ 150 KB of JSON, and typical rubrics
/// (4 dims × 3 samples) land near 5 KB.
pub const MAX_REASONING_CHARS: usize = 600;
pub const MAX_REASONINGS_PER_DIM: usize = 8;
pub const MAX_DIMENSIONS: usize = 32;
pub const MAX_NOTES: usize = 8;

/// One dimension's contribution to a judged verdict, kept so a stored score can answer *why*.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ScoreDim {
    pub key: String,
    /// The aggregated (mean-over-samples) dimension score.
    pub value: f64,
    pub weight: f64,
    /// The rubric's gating floor for this dimension, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor: Option<f64>,
    /// True when `value` fell below `floor` — the reason a high overall can still fail. On a
    /// merged cell this is the OR across the cells merged, so it can be true while the merged
    /// (mean) `value` clears the floor; read `floor_hits`/`floor_of` for the shape.
    #[serde(default)]
    pub floor_hit: bool,
    /// How many contributing observations fell below `floor`, and how many there were. One
    /// judged verdict reports its own; a merged cell reports the tally across what it merged.
    ///
    /// `floor_hit` alone cannot separate a dimension that crossed on **every** observation from
    /// one that crossed on **one of five**, because an OR reduces both to `true` — and that is
    /// exactly the difference between a boundary the candidate always hits and one it sometimes
    /// does. The count carries its own denominator so the two are never confused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor_hits: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor_of: Option<u32>,
    /// The judge's reasoning, one entry per sample that parsed (sample order). Every sample is kept:
    /// its reasoning tokens were paid for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasoning: Vec<String>,
    /// The dimension was not measured for this verdict (an `exec` sandbox that could not run, a
    /// `grounding` output with zero claims). `value` is a placeholder; it left the overall entirely.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub voided: bool,
    /// The judge answered **not applicable** for this dimension (a rubric dimension with
    /// `allow_na`). Always also `voided` — no score, out of the overall with its weight — but
    /// distinct from an outage: the measurement happened and found nothing to measure.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_applicable: bool,
    /// `grounding` only: the per-claim verdicts and counters behind `value`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grounding: Option<crate::grounding::GroundingDetail>,
}

/// Structured provenance for a judged verdict: the per-dimension breakdown plus the reliability
/// signals (agreement, sample accounting, bias/injection flags) that produced the scalar `value` on
/// [`Score`]. Additive and nullable — a score posted without it is still a valid score.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ScoreDetail {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dimensions: Vec<ScoreDim>,
    /// Cross-sample agreement on the overall score (1.0 = the samples agreed exactly).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agreement: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub samples_requested: Option<u32>,
    /// How many of the requested samples yielded a usable verdict.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub samples_parsed: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_failures: Option<u32>,
    /// Pairwise only: swapping A/B flipped the winner, so the verdict collapsed to a tie.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position_bias: Option<bool>,
    /// The judged content imitated a prompt boundary and was neutralized (see engine `fence`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub injection_suspected: Option<bool>,
    /// `"exact"` when every sampling control the judge provider exposes was pinned (temperature 0 +
    /// a fixed seed); `"best-effort"` when the path exposed no seed, no knobs at all, or rejected
    /// the ones we asked for. On a best-effort verdict, cross-sample agreement partly measures
    /// sampling noise rather than genuine ambiguity — so the number means less.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub determinism: Option<String>,
    /// Judge text not tied to a dimension (a freeform verdict's rationale, a pairwise rationale).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// For a **whole-trace** verdict: what it judged (span count + the fingerprint of the judged
    /// root exchange). Stamped by the API on `POST /v1/traces/:id/score`; a trace read compares it
    /// against the trace as it now stands so a verdict that stopped describing its trace says so
    /// instead of aging silently. `None` on every non-trace score.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<crate::trace::TraceCoverage>,
    /// How many PII spans the ingest scrub had already replaced in the evidence this verdict was
    /// computed from ([`crate::LlmEvent::redaction`]'s `spans`, copied at judge time).
    ///
    /// The judge reads the *stored* text, so a scrub that mangled a payload silently changes what
    /// was judged — D14's un-observable defect, now observable at the verdict rather than only at
    /// the row. `Some(0)` is a scrubbed-and-untouched payload; `None` is a verdict whose event
    /// carried no stamp at all, which is a weaker statement and kept distinct from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_redacted_spans: Option<u32>,
    /// For a compare cell: what generating the judged candidates spent — tokens, the reasoning
    /// share, latency, cost. Persisted here, per case, so a run's thinking can be read back case by
    /// case past the report's bounded preview. `None` on every verdict that generated nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<crate::gen_spend::GenerationFacts>,
    /// The answer that was judged, capped (see [`crate::candidate`]). Omitted when not stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate: Option<crate::candidate::Candidate>,
}

/// Truncate on a char boundary, marking that it happened.
pub(crate) fn cap_str(s: &str) -> String {
    if s.chars().count() <= MAX_REASONING_CHARS {
        return s.to_string();
    }
    let mut out: String = s.chars().take(MAX_REASONING_CHARS - 1).collect();
    out.push('…');
    out
}

impl ScoreDetail {
    /// Enforce the storage bounds. Applied by the API on every insert, so a client that posts an
    /// unbounded detail cannot balloon a hot score row.
    pub fn capped(mut self) -> Self {
        self.dimensions.truncate(MAX_DIMENSIONS);
        for d in &mut self.dimensions {
            d.reasoning.truncate(MAX_REASONINGS_PER_DIM);
            for r in &mut d.reasoning {
                *r = cap_str(r);
            }
            d.grounding = d.grounding.take().map(|g| g.capped());
        }
        // `determinism` is a closed vocabulary (`DETERMINISM_LEVELS`): a stamp outside it would
        // become a fourth level downstream (rigor folds, leaderboard filters). Case/space variants
        // are canonicalized; anything else is dropped to "not recorded" with the reason kept as a
        // note, so the verdict stays honest without a producer's typo being silently erased.
        if let Some(raw) = self.determinism.take() {
            match crate::canon_determinism(&raw) {
                Some(canon) => self.determinism = Some(canon),
                None => {
                    // Make room, so the reason itself cannot be the note the cap drops.
                    self.notes.truncate(MAX_NOTES - 1);
                    self.notes.push(format!(
                        "determinism label {} is outside the vocabulary ({}); not recorded",
                        cap_str(&raw).chars().take(40).collect::<String>(),
                        crate::collective::rigor::DETERMINISM_LEVELS.join("|")
                    ));
                }
            }
        }
        self.notes.truncate(MAX_NOTES);
        for n in &mut self.notes {
            *n = cap_str(n);
        }
        // The runner caps the answer it stores; a client posting its own detail is held to the
        // same bound here, and an answer already marked cut stays marked.
        self.candidate = self.candidate.take().map(|c| {
            let mut kept = crate::candidate::Candidate::capped(&c.text);
            kept.truncated |= c.truncated;
            kept
        });
        self
    }

    /// True when nothing meaningful is recorded (so callers can store `None` instead of `{}`).
    pub fn is_empty(&self) -> bool {
        *self == ScoreDetail::default()
    }
}

/// What kind of verdict a [`Score`] is.
///
/// `Score.rubric` is one free-text column carrying six different encodings — a bare rubric name,
/// `bench:{name}`, `{name}:{label}#case{i}`, a pairwise label, `lt:calibration:…`, a trace rubric —
/// so every consumer had to parse a string to find out what it was reading, and the alerting path
/// keyed its window on that string. A compare cell therefore minted a **unique key per case**, and a
/// window that never sees the same key twice never accumulates: `score_drop` could not fire on a
/// benchmark's case stream at all.
///
/// Typed here, defaulted to [`ScoreKind::Freeform`], and the legacy `rubric` string is kept verbatim
/// beside it — this classifies existing verdicts rather than replacing their identity.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ScoreKind {
    /// An ad-hoc verdict with no rubric behind it (the online scorer's default judge).
    #[default]
    Freeform,
    /// Judged against a stored [`crate::Rubric`]; `rubric_id` names it.
    Rubric,
    /// One case of a benchmark run.
    BenchCase,
    /// One (target × case) cell of a comparison matrix.
    CompareCell,
    /// One game of a pairwise comparison.
    PairwiseGame,
    /// A judge-calibration probe (`lt:calibration:…`), not a product verdict.
    Calibration,
    /// A whole-trace verdict, anchored to the trace's root span.
    Trace,
    /// A kind this binary does not know — a newer writer's verdict read by an older reader. Kept as
    /// a variant rather than silently folded into `Freeform`, which would misfile it.
    #[serde(other)]
    Other,
}

impl ScoreKind {
    /// The stable wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            ScoreKind::Freeform => "freeform",
            ScoreKind::Rubric => "rubric",
            ScoreKind::BenchCase => "bench_case",
            ScoreKind::CompareCell => "compare_cell",
            ScoreKind::PairwiseGame => "pairwise_game",
            ScoreKind::Calibration => "calibration",
            ScoreKind::Trace => "trace",
            ScoreKind::Other => "other",
        }
    }

    /// Parse a wire string; `None` for anything outside the vocabulary, so a filter can 400 on a
    /// typo instead of answering with an empty page.
    pub fn parse(s: &str) -> Option<Self> {
        ScoreKind::ALL
            .into_iter()
            .find(|k| k.as_str() == s.trim().to_ascii_lowercase())
    }

    /// Every kind, so a filter validator derives its accepted set from the enum.
    pub const ALL: [ScoreKind; 8] = [
        ScoreKind::Freeform,
        ScoreKind::Rubric,
        ScoreKind::BenchCase,
        ScoreKind::CompareCell,
        ScoreKind::PairwiseGame,
        ScoreKind::Calibration,
        ScoreKind::Trace,
        ScoreKind::Other,
    ];

    /// Whether this kind is **per-case** work inside a larger run.
    ///
    /// These are the kinds whose legacy `rubric` string embeds a case index, which is what made
    /// every one of them a unique alert key. An alert window rolls them up under the run's benchmark
    /// instead, so a benchmark's case stream is one accumulating series again.
    pub fn is_run_case(self) -> bool {
        matches!(
            self,
            ScoreKind::BenchCase | ScoreKind::CompareCell | ScoreKind::PairwiseGame
        )
    }
}

/// A stored judge result, optionally tied to the event it scored.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Score {
    #[serde(default = "crate::new_id")]
    pub id: String,
    /// Defaulted so a keyed poster can omit it (the API derives it from the API key).
    #[serde(default)]
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String>,
    /// The verdict's **human-readable label**, kept verbatim for every existing consumer: a bare
    /// rubric name, `bench:{name}`, `{name}:{label}#case{i}`, `lt:calibration:…`. Six encodings in
    /// one column, which is why it is no longer the identity — [`Score::rubric_id`] and
    /// [`Score::kind`] are.
    pub rubric: String,
    /// The [`crate::Rubric`] this verdict was judged against, when there was one. `None` for a
    /// freeform verdict, and for a verdict written before the column existed.
    ///
    /// This is the join the label could never be: a rubric renamed between two runs used to make
    /// them two unrelated series, and two rubrics that happened to share a name used to look like
    /// one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rubric_id: Option<String>,
    /// What sort of verdict this is. Defaults to [`ScoreKind::Freeform`] so every stored score
    /// deserializes; the runner stamps the real kind at every producer.
    #[serde(default)]
    pub kind: ScoreKind,
    pub value: f64,
    #[serde(default = "one")]
    pub max: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    /// Structured provenance for this verdict (per-dimension breakdown, agreement, sample
    /// accounting, bias flags). Additive and nullable: pre-existing clients that never send or read
    /// it keep working. Persisted by the SQLite backend; other backends default it to `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<ScoreDetail>,
    /// The [`BenchmarkRun`] this verdict belongs to, when it came from a benchmark. Without it, two
    /// runs of the same benchmark are distinguishable only by `created_at` ordering, so "why did run
    /// 47 fail?" has no query. The runner mints the run id **before** judging and stamps it on every
    /// case it posts, so the run's cases exist even if the run row is never written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// 1-based position of the case within the run's dataset (pairwise: the case a game was played
    /// on, so it repeats across that case's games). Ordering key for the run's case listing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case_index: Option<u32>,
    /// Judge model, e.g. `claude-haiku-4-5`.
    pub scored_by: String,
    /// Cost of the judge call. Recorded for visibility (Agent SDK credit burn); never throttled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default = "Timestamp::now")]
    pub created_at: Timestamp,
}

impl Score {
    /// The **series key** an alert window accumulates this verdict under.
    ///
    /// Two failures it fixes, both from keying on the free-text label:
    ///
    /// 1. A rubric renamed between runs split one series into two, and two rubrics sharing a name
    ///    merged into one. `rubric_id` is stable across a rename and unique across a collision, so
    ///    it wins whenever the row carries it.
    /// 2. A per-case label (`{name}:{label}#case7`, `bench:x#case7`) is unique per case, so the
    ///    window never saw the same key twice and `score_drop` could not fire on a benchmark's case
    ///    stream at all. Run cases therefore roll up under the run's benchmark — the label with the
    ///    `#case…` suffix removed, which is exactly the benchmark-scoped prefix the producers build.
    ///
    /// Falls back to the label for a pre-typing row, so an existing alert window keeps its history
    /// rather than resetting on upgrade.
    pub fn alert_key(&self) -> String {
        if self.kind.is_run_case() {
            if let Some(id) = &self.rubric_id {
                return id.clone();
            }
            if let Some((prefix, _)) = self.rubric.split_once("#case") {
                return prefix.to_string();
            }
            return self.rubric.clone();
        }
        // A calibration probe measures the judge, not the product: it must never accumulate in the
        // rubric's own quality series (where a κ of 0.4 reads as a collapse in product quality).
        // The reserved `lt:calibration:<judge>` label names the judge; the rubric id, when the
        // calibration was run under one, keeps two rubrics' κ histories apart.
        if self.kind == ScoreKind::Calibration {
            return match &self.rubric_id {
                Some(id) => format!("{}:{id}", self.rubric),
                None => self.rubric.clone(),
            };
        }
        self.rubric_id
            .clone()
            .unwrap_or_else(|| self.rubric.clone())
    }
}

/// One case in a benchmark dataset. `output` is the candidate to judge; `expected` is an optional
/// reference answer the judge can compare against.
#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BenchmarkCase {
    pub input: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// The rung this case was graded at (M27), carried over from the `DatasetItem` it came from so
    /// a run's stored `dataset` still says which cases were the hard ones. `None` is ungraded, not
    /// medium — see [`crate::dataset::Difficulty`].
    ///
    /// Tolerant on the way in from storage, strict on the way in from an operator: an inline case
    /// posted to `create_benchmark` with a rung this ladder does not name refuses the whole request
    /// (`lighttrack-api`'s `difficulty_input`), because that is where the 8-of-18 silently-ungraded
    /// benchmark came from. Reading the stored `dataset` column back still degrades.
    #[serde(
        default,
        deserialize_with = "crate::dataset::de_difficulty",
        skip_serializing_if = "Option::is_none"
    )]
    pub difficulty: Option<crate::dataset::Difficulty>,
    /// A case the agent's inner loop (`lt-runner try`) never runs and the gate always does — the
    /// spec's `holdout: true`. Absent means a dev case; `false` is never written.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub holdout: bool,
    // Track residue (M32): appended as one block. Every key is absent from the wire when unset,
    // so a case that names none of them serialises, and therefore digests, as it did before.
    /// A stable name for the case, unique within its benchmark: what a proposal, a run report's
    /// `cases[].id` and the case statistics call it once the list has been edited and positions
    /// have moved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The recorded event this case's `input` was taken from (a spec's `source.event`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_event_id: Option<String>,
    /// What the case measured when it was mined. Exactly [`crate::CaseClass`]'s three values;
    /// whether an agent may see a case is a different axis under a different key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<crate::case_stats::CaseClass>,
    /// The revision a task-shaped case's workspace starts at. Read by an `agent` target, which
    /// checks it out into a throwaway worktree; absent means `HEAD`. Other target kinds ignore it.
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    /// Literal environment added to this case's `exec` checks, on top of the rubric's `check.env`
    /// (the case wins a clash). Names answer to [`crate::case_env::validate_case_env`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<std::collections::BTreeMap<String, String>>,
}

/// Reserved key under a benchmark's free-form `target` object carrying its opt-in recurrence
/// interval in seconds. The API writes it (folding recurrence into `target` so the SQLite/Postgres
/// schema stays untouched) and the runner reads it to decide due-ness — two crates that must agree
/// on one spelling. Defined here as the single authority both import, so a rename can't leave one
/// side silently reading `None` for every benchmark and stopping recurrence with no error.
pub const RECURRENCE_KEY: &str = "schedule_interval_secs";

/// Reserved key under a benchmark's `target` object naming the dataset a failing online verdict
/// under this benchmark's rubric appends to (M24).
///
/// Folded into `target` for the same reason [`RECURRENCE_KEY`] is: a policy field that only some
/// benchmarks set does not earn a column in three backends' `benchmarks` table, and a reserved key
/// both the API and the runner import from one place cannot drift the way two spellings of a column
/// name would. The value is a dataset **name**, not an id — the whole point is that it survives
/// forking, and a fork mints a new id.
pub const REGRESSION_DATASET_KEY: &str = "regression_dataset";

/// Every key the product reserves inside a benchmark's otherwise free-form `target` object.
///
/// The list exists because the reservation has to be checkable at the door a caller posts through,
/// not only at the readers. A reserved key whose meaning is host policy and whose value arrives
/// from a caller is not reserved at all: whatever a caller wrote under the name is read as the
/// policy, and the next key this product carves out of `target` captures whatever callers already
/// keep under that name. Enumeration is the weaker of the two available reservations — it can only
/// protect names already invented — so the door refuses the listed names with the repair spelled
/// out, and each reserved key gets a request field of its own so the host stays the only writer.
pub const RESERVED_TARGET_KEYS: &[&str] = &[
    RECURRENCE_KEY,
    REGRESSION_DATASET_KEY,
    // Track residue (M32): `POST /v1/replays` is the only writer.
    crate::replay::REPLAY_KEY,
];

/// The reserved keys a `target` value occupies, in [`RESERVED_TARGET_KEYS`] order.
///
/// Empty for a matrix target (a JSON array has no room for a sibling key), for a scalar and for an
/// absent one — those shapes cannot carry a reservation, so there is nothing to refuse.
pub fn reserved_target_keys_in(target: &Value) -> Vec<&'static str> {
    let Some(map) = target.as_object() else {
        return Vec::new();
    };
    RESERVED_TARGET_KEYS
        .iter()
        .copied()
        .filter(|k| map.contains_key(*k))
        .collect()
}

/// A benchmark definition: a dataset + rubric + judge run repeatedly to track quality over time.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Benchmark {
    #[serde(default = "crate::new_id")]
    pub id: String,
    #[serde(default)]
    pub project_id: String,
    pub name: String,
    pub rubric: String,
    #[serde(default = "default_judge_model")]
    pub judge_model: String,
    /// How to produce outputs to judge (e.g. an endpoint, a model+prompt). Free-form for now.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub target: Value,
    /// Reference to an external case dataset (path/URI/table), if not inlined in `dataset`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset_ref: Option<String>,
    /// Optional structured rubric (id) for per-dimension judging; falls back to `rubric` text if unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rubric_id: Option<String>,
    /// Inline dataset of cases.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dataset: Vec<BenchmarkCase>,
    /// Baseline mean score to detect regressions against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_score: Option<f64>,
    /// The key of the declared use case this benchmark certifies, if any. Validated against the
    /// project's registry at create time; absent stays allowed - an unbenchmarked use case is a
    /// finding in the coverage report, never a refusal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_case: Option<String>,
    #[serde(default = "Timestamp::now")]
    pub created_at: Timestamp,
}

impl Benchmark {
    /// The dataset name failing verdicts under this benchmark append to, if the policy is set
    /// ([`REGRESSION_DATASET_KEY`]). `None` — the default — means failures are not mined, which is
    /// what every benchmark did before M24.
    pub fn regression_dataset(&self) -> Option<&str> {
        self.target
            .get(REGRESSION_DATASET_KEY)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }
}

fn default_judge_model() -> String {
    "haiku".to_string()
}

/// One execution of a [`Benchmark`].
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BenchmarkRun {
    #[serde(default = "crate::new_id")]
    pub id: String,
    pub benchmark_id: String,
    #[serde(default = "Timestamp::now")]
    pub started_at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<Timestamp>,
    #[serde(default)]
    pub n_cases: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mean_score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass_rate: Option<f64>,
    #[serde(default)]
    pub cost_usd: f64,
    /// The runner's verdict for the run. Minted by the runner's `significance_verdict` and
    /// `aggregate_status`: `passed` | `regressed` | `no_baseline`, or `partial` (a cost ceiling cut
    /// the run) | `cancelled` (an operator did); `running` marks a run whose finish never arrived,
    /// and `completed` is the serde default a row with no status reads as. The four-word list this
    /// doc used to carry predated every status but the first two.
    #[serde(default = "default_run_status")]
    pub status: String,
    // Phase 3.6a: response-time + token aggregates for the run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p50_latency_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p95_latency_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
    /// Phase 3.6c: per-dimension breakdown + recommendations/healing for this run.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub report: Value,
}

fn default_run_status() -> String {
    "completed".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn score(kind: ScoreKind, rubric: &str, rubric_id: Option<&str>) -> Score {
        Score {
            id: "s".into(),
            project_id: "p".into(),
            event_id: None,
            rubric: rubric.into(),
            rubric_id: rubric_id.map(str::to_string),
            kind,
            value: 0.5,
            max: 1.0,
            pass: None,
            reasoning: None,
            detail: None,
            run_id: None,
            case_index: None,
            scored_by: "judge".into(),
            cost_usd: None,
            created_at: Timestamp::now(),
        }
    }

    #[test]
    fn every_kind_round_trips_through_its_wire_string() {
        for k in ScoreKind::ALL {
            assert_eq!(ScoreKind::parse(k.as_str()), Some(k), "{k:?}");
        }
        assert_eq!(ScoreKind::parse("BENCH_CASE"), Some(ScoreKind::BenchCase));
        assert_eq!(ScoreKind::parse("nonsense"), None, "a typo is not a kind");
    }

    /// A verdict written before typing existed must read as a freeform score with no rubric id,
    /// not fail to deserialize.
    #[test]
    fn a_pre_typing_score_reads_as_freeform() {
        let legacy: Score = serde_json::from_value(json!({
            "id": "s1", "project_id": "p1", "rubric": "quality",
            "value": 0.8, "max": 1.0, "scored_by": "judge",
            "created_at": "2026-01-01T00:00:00Z"
        }))
        .expect("legacy score");
        assert_eq!(legacy.kind, ScoreKind::Freeform);
        assert!(legacy.rubric_id.is_none());
        // …and its alert key is the label it always had, so an existing window keeps its history.
        assert_eq!(legacy.alert_key(), "quality");
    }

    /// A kind a newer writer introduced must not be silently misfiled as `freeform`.
    #[test]
    fn an_unknown_kind_reads_as_other_not_as_freeform() {
        let s: Score = serde_json::from_value(json!({
            "id": "s1", "project_id": "p1", "rubric": "x", "kind": "some_future_kind",
            "value": 0.8, "max": 1.0, "scored_by": "j", "created_at": "2026-01-01T00:00:00Z"
        }))
        .expect("forward-compatible");
        assert_eq!(s.kind, ScoreKind::Other);
    }

    /// The defect this closes: a per-case label is unique per case, so a window keyed on it never
    /// sees the same key twice, and a drop alert can never accumulate over a benchmark's cases.
    #[test]
    fn run_cases_roll_up_under_their_benchmark_instead_of_one_key_per_case() {
        let keys: Vec<String> = (1..=3)
            .map(|i| {
                score(
                    ScoreKind::CompareCell,
                    &format!("quality:gpt-5.4#case{i}"),
                    None,
                )
                .alert_key()
            })
            .collect();
        assert_eq!(
            keys,
            vec!["quality:gpt-5.4"; 3],
            "three cases, one accumulating series"
        );
        assert_eq!(
            score(ScoreKind::BenchCase, "bench:quality#case9", None).alert_key(),
            "bench:quality"
        );
    }

    /// Adding a `ScoreKind` breaks this build until the wildcard-free match and `listed` are
    /// updated, and `assert_exhaustive` then fails until `ALL` agrees.
    #[test]
    fn all_lists_every_score_kind() {
        let listed = [
            ScoreKind::Freeform,
            ScoreKind::Rubric,
            ScoreKind::BenchCase,
            ScoreKind::CompareCell,
            ScoreKind::PairwiseGame,
            ScoreKind::Calibration,
            ScoreKind::Trace,
            ScoreKind::Other,
        ];
        for k in listed {
            match k {
                ScoreKind::Freeform
                | ScoreKind::Rubric
                | ScoreKind::BenchCase
                | ScoreKind::CompareCell
                | ScoreKind::PairwiseGame
                | ScoreKind::Calibration
                | ScoreKind::Trace
                | ScoreKind::Other => {}
            }
        }
        crate::vocab_check::assert_exhaustive(&ScoreKind::ALL, &listed);
    }

    #[test]
    fn the_exhaustiveness_helper_can_go_red() {
        let r = std::panic::catch_unwind(|| {
            crate::vocab_check::assert_exhaustive(&[1, 2], &[1, 2, 3]);
        });
        assert!(r.is_err(), "a variant missing from ALL must fail");
        let r = std::panic::catch_unwind(|| {
            crate::vocab_check::assert_exhaustive(&[1, 2, 2], &[1, 2]);
        });
        assert!(r.is_err(), "a duplicate in ALL must fail");
    }

    #[test]
    fn a_determinism_stamp_is_clamped_to_the_closed_vocabulary_with_a_recorded_reason() {
        let with = |d: &str| {
            ScoreDetail {
                determinism: Some(d.into()),
                ..Default::default()
            }
            .capped()
        };
        let d = with(" Exact ");
        assert_eq!(d.determinism.as_deref(), Some("exact"));
        assert!(d.notes.is_empty());
        let d = with("perfectly-reproducible");
        assert!(d.determinism.is_none(), "an invented level is not stored");
        assert!(
            d.notes[0].contains("perfectly-reproducible"),
            "{:?}",
            d.notes
        );
        // Idempotent, and the reason survives a full notes list.
        assert_eq!(d.clone().capped(), d);
        let full = ScoreDetail {
            determinism: Some("bogus".into()),
            notes: (0..MAX_NOTES).map(|i| format!("n{i}")).collect(),
            ..Default::default()
        }
        .capped();
        assert_eq!(full.notes.len(), MAX_NOTES);
        assert!(full.notes.last().unwrap().contains("bogus"));
    }

    #[test]
    fn an_oversized_posted_candidate_is_capped_on_insert_and_stays_marked() {
        use crate::candidate::{Candidate, MAX_CANDIDATE_CHARS};
        let d = ScoreDetail {
            candidate: Some(Candidate {
                text: "x".repeat(MAX_CANDIDATE_CHARS * 2),
                truncated: false,
            }),
            ..Default::default()
        }
        .capped();
        let c = d.candidate.clone().expect("kept");
        assert_eq!(c.text.len(), MAX_CANDIDATE_CHARS);
        assert!(c.truncated);
        assert_eq!(d.clone().capped(), d, "idempotent");
        let already = ScoreDetail {
            candidate: Some(Candidate {
                text: "short".into(),
                truncated: true,
            }),
            ..Default::default()
        }
        .capped();
        assert!(
            already.candidate.unwrap().truncated,
            "a producer's mark survives"
        );
    }

    /// κ from a calibration run is the judge's series, never the rubric's quality series, even when
    /// the row carries the rubric id it was measured under.
    #[test]
    fn calibration_scores_key_on_the_reserved_judge_series_not_the_rubric() {
        let label = "lt:calibration:anthropic/haiku";
        let cal = score(ScoreKind::Calibration, label, Some("rub-1"));
        let quality = score(ScoreKind::Rubric, "quality", Some("rub-1"));
        assert_eq!(cal.alert_key(), "lt:calibration:anthropic/haiku:rub-1");
        assert_ne!(cal.alert_key(), quality.alert_key());
        // Rubric-less calibration keys on the reserved label alone.
        assert_eq!(
            score(ScoreKind::Calibration, label, None).alert_key(),
            label
        );
        // Two rubrics calibrated against one judge are two series.
        assert_ne!(
            cal.alert_key(),
            score(ScoreKind::Calibration, label, Some("rub-2")).alert_key()
        );
    }

    /// `rubric_id` takes precedence where the row carries one: a rubric renamed between two runs
    /// used to split one series into two, and two rubrics sharing a name used to merge into one.
    #[test]
    fn the_rubric_id_is_the_key_when_the_row_carries_one() {
        assert_eq!(
            score(ScoreKind::Rubric, "renamed-since", Some("rub-1")).alert_key(),
            "rub-1"
        );
        assert_eq!(
            score(ScoreKind::BenchCase, "bench:x#case4", Some("rub-1")).alert_key(),
            "rub-1"
        );
    }

    #[test]
    fn only_the_per_case_kinds_are_run_cases() {
        for k in ScoreKind::ALL {
            let expect = matches!(
                k,
                ScoreKind::BenchCase | ScoreKind::CompareCell | ScoreKind::PairwiseGame
            );
            assert_eq!(k.is_run_case(), expect, "{k:?}");
        }
    }

    /// A benchmark stored before M27 has cases with no `difficulty` key, and a run that reads one
    /// back and writes it again must not invent a grade for it.
    #[test]
    fn a_pre_m27_case_round_trips_byte_identically() {
        let stored = r#"{"input":"2+2","expected":"4"}"#;
        let case: BenchmarkCase = serde_json::from_str(stored).expect("parse");
        assert_eq!(case.difficulty, None);
        assert_eq!(serde_json::to_string(&case).expect("ser"), stored);
    }

    /// The grade a case carries is the one the dataset item was graded at, and an unreadable one
    /// costs the field rather than the case.
    #[test]
    fn a_case_carries_its_rung_and_degrades_an_unknown_one() {
        let graded: BenchmarkCase =
            serde_json::from_value(json!({ "input": "i", "difficulty": "hard" })).expect("case");
        assert_eq!(graded.difficulty, Some(crate::dataset::Difficulty::Hard));

        let odd: BenchmarkCase =
            serde_json::from_value(json!({ "input": "i", "difficulty": "brutal" }))
                .expect("an unreadable grade must not take the case with it");
        assert_eq!(odd.difficulty, None);
        assert_eq!(odd.input, "i");
    }

    /// A reserved key inside a free-form object a caller writes is read as policy, whoever put it
    /// there. The control is the neighbouring key: an unreserved name reads as nothing, so this
    /// test can tell "the host claimed a name" apart from "the host reads any string".
    #[test]
    fn a_caller_written_reserved_key_reads_as_host_policy() {
        let caller_authored = Benchmark {
            id: "b".into(),
            project_id: "p".into(),
            name: "n".into(),
            rubric: "r".into(),
            judge_model: "m".into(),
            target: json!({ "endpoint": "https://x", REGRESSION_DATASET_KEY: "my-own-note" }),
            dataset_ref: None,
            rubric_id: None,
            dataset: vec![],
            baseline_score: None,
            use_case: None,
            created_at: Timestamp::now(),
        };
        assert_eq!(caller_authored.regression_dataset(), Some("my-own-note"));

        let control = Benchmark {
            target: json!({ "endpoint": "https://x", "regression_notes": "my-own-note" }),
            ..caller_authored.clone()
        };
        assert_eq!(control.regression_dataset(), None);
    }

    #[test]
    fn reserved_keys_are_reported_by_name_and_only_when_present() {
        assert_eq!(
            reserved_target_keys_in(&json!({ "endpoint": "https://x" })),
            Vec::<&str>::new()
        );
        assert_eq!(
            reserved_target_keys_in(&json!({ RECURRENCE_KEY: 60, "endpoint": "https://x" })),
            vec![RECURRENCE_KEY]
        );
        assert_eq!(
            reserved_target_keys_in(&json!({ REGRESSION_DATASET_KEY: "d", RECURRENCE_KEY: 60 })),
            vec![RECURRENCE_KEY, REGRESSION_DATASET_KEY]
        );
        // A matrix target has no room for a sibling key, and neither has a scalar: nothing to
        // report rather than a panic on `as_object`.
        assert_eq!(
            reserved_target_keys_in(&json!([{ "provider": "openai" }])),
            Vec::<&str>::new()
        );
        assert_eq!(reserved_target_keys_in(&json!(null)), Vec::<&str>::new());
    }
}
