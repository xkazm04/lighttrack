//! LLM-as-judge: provider-agnostic judging built on [`crate::generate`]. The judge is a structured
//! generation — we ask for JSON (schema-enforced) and parse the verdict from the model's text — so
//! any provider judges. Unparseable output triggers one repair re-ask before a sample is dropped.

use serde_json::Value;

use lighttrack_core::Rubric;

use crate::parse::{extract_json_value, Parsed};
use crate::pool;
use crate::prompts::{build_rubric_prompt, build_rubric_schema, Prompt};
use crate::scorers::{self, DetScore};
use crate::{
    Determinism, EngineConfig, EngineError, GenOutcome, Result, RubricOutcome, TextOutcome,
};
use aggregate::aggregate;
use grounding::Grounding;
use spend::Failed;

/// A seam over candidate generation. Production dispatches each judge sample to the configured
/// provider/model; tests drive a deterministic fake. The `index` identifies the sample so a fake can
/// answer deterministically regardless of concurrency; the repair re-ask reuses the same index. This
/// lets the scoring/gating math in [`judge_with`] be unit-tested without burning live API calls. The
/// `Sync` bound lets samples be judged concurrently (bounded by `jobs`) across scoped threads.
pub(crate) trait Generator: Sync {
    fn generate(&self, index: usize, prompt: &str) -> Result<GenOutcome>;
}

/// The production generator: each call hits the real provider dispatch with the judge schema enforced.
struct ProviderGen<'a> {
    cfg: &'a EngineConfig,
    provider: &'a str,
    model: &'a str,
    schema: Option<Value>,
    /// More than one sample was asked for: draw each one unpinned and stamp it `sampled`.
    sampled: bool,
}

/// Build the production generator for a schema-enforced judge call. Shared with [`batch`], whose
/// calls must reach the provider through exactly this path — same determinism request, same dispatch.
pub(crate) fn provider_gen<'a>(
    cfg: &'a EngineConfig,
    provider: &'a str,
    model: &'a str,
    schema: Value,
    samples: u32,
) -> impl Generator + 'a {
    ProviderGen {
        cfg,
        provider,
        model,
        schema: Some(schema),
        sampled: samples > 1,
    }
}

impl Generator for ProviderGen<'_> {
    fn generate(&self, _index: usize, prompt: &str) -> Result<GenOutcome> {
        // Self-consistency is a distribution, and a pinned request has none: N draws at temperature
        // 0 and one seed over one prompt are one draw billed N times, so `agreement` would read 1.0
        // however ambiguous the case. Several samples are therefore drawn unpinned and say so —
        // the same rule `--gen-samples > 1` follows on the generation half.
        if self.sampled {
            let mut out = crate::providers::generate(
                self.cfg,
                self.provider,
                self.model,
                None,
                prompt,
                self.schema.as_ref(),
            )?;
            out.determinism = Determinism::Sampled;
            return Ok(out);
        }
        // A single verdict is a measurement: request deterministic sampling (temperature 0 + fixed
        // seed where the provider takes one), so re-running an eval reproduces its score.
        crate::providers::generate_deterministic(
            self.cfg,
            self.provider,
            self.model,
            None,
            prompt,
            self.schema.as_ref(),
        )
    }
}

/// One rubric sample's parsed dimensions: `(key, clamped score, reasoning)` for every dimension.
/// The score is `None` when the judge answered **not applicable** for an `allow_na` dimension.
type SampleDims = Vec<(String, Option<f64>, String)>;

/// Parse a `[provider/]model` judge spec into (provider, model). No prefix => anthropic (claude -p).
///
/// The rule itself is `lighttrack_core::split_judge_spec`, shared with every reader that has to
/// find a verdict or a calibration by the judge a benchmark names.
pub fn parse_judge_spec(spec: &str) -> (String, String) {
    lighttrack_core::split_judge_spec(spec)
}

/// Parse one judge response into `(key, score, reasoning)` for *every* rubric dimension. Scores are
/// clamped to `[0.0, 1.0]`. Returns [`EngineError::Parse`] — carrying the raw output — when the
/// response has no JSON object, or when any dimension's score is absent or non-numeric, so an
/// unparseable verdict is a loud, audited failure rather than a silent all-zero score.
fn parse_sample(raw: &str, rubric: &Rubric) -> Result<SampleDims> {
    let out = extract_json_value(raw);
    if out.is_null() {
        return Err(EngineError::Parse(format!(
            "no JSON object in rubric judge output: {raw}"
        )));
    }
    parse_sample_value(&out, rubric)
}

/// Read one already-extracted verdict object into per-dimension scores. Split from [`parse_sample`]
/// so a batched response's entries — which arrive as elements of an array, not as whole documents —
/// are read by exactly the same rules as a single verdict.
pub(crate) fn parse_sample_value(out: &Value, rubric: &Rubric) -> Result<SampleDims> {
    let raw = out;
    let mut dims = Vec::with_capacity(rubric.dimensions.len());
    // Only the dimensions the model was actually asked about; deterministic ones are scored locally.
    for d in rubric.dimensions.iter().filter(|d| d.kind.is_llm()) {
        let obj = out.get(&d.key);
        let reasoning = obj
            .and_then(|o| o.get("reasoning"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        // Only a dimension the rubric lets be N/A can be; on any other the flag is not read, so a
        // judge cannot talk its way out of scoring a dimension it was never offered the exit on.
        let na = d.allow_na
            && obj
                .and_then(|o| o.get("applicable"))
                .and_then(Value::as_bool)
                == Some(false);
        if na {
            dims.push((d.key.clone(), None, reasoning));
            continue;
        }
        let score = obj
            .and_then(|o| o.get("score"))
            .and_then(Value::as_f64)
            .ok_or_else(|| {
                EngineError::Parse(format!(
                    "rubric judge output missing numeric score for dimension '{}': {raw}",
                    d.key
                ))
            })?
            .clamp(0.0, 1.0);
        dims.push((d.key.clone(), Some(score), reasoning));
    }
    Ok(dims)
}

/// Weighted mean of (dimension, score) pairs using the rubric's weights.
fn weighted(dims: &[(String, f64)], rubric: &Rubric) -> f64 {
    let (mut num, mut den) = (0.0, 0.0);
    for (key, score) in dims {
        let w = rubric
            .dimensions
            .iter()
            .find(|d| &d.key == key)
            .map(|d| d.weight)
            .unwrap_or(1.0);
        num += score * w;
        den += w;
    }
    if den > 0.0 {
        num / den
    } else {
        0.0
    }
}

/// Free-form text generation (anonymization / healing paragraphs) on the configured judge spec.
///
/// `cfg.model` is a `[provider/]model[@effort]` spec, so it is resolved by the same parser and
/// dispatched through the same door ([`crate::providers::generate`]) as every judge call. This used
/// to hand the raw spec to `claude -p`: `anthropic/opus@xhigh` reached the CLI as the model id
/// `anthropic/opus`, and `gemini/...` went to Claude at all, while the judges in the same run read
/// the identical field as (provider, model). One field, two readers, two meanings.
pub fn run_text(cfg: &EngineConfig, prompt: &str) -> Result<TextOutcome> {
    let (provider, model) = parse_judge_spec(&cfg.model);
    let out = crate::providers::generate(cfg, &provider, &model, None, prompt, None)?;
    Ok(TextOutcome {
        text: out.output,
        cost_usd: out.cost_usd,
        model: out.model,
        latency_ms: out.latency_ms,
    })
}

/// Judge one case against a rubric, averaging over `samples` (self-consistency). Overall + pass are
/// computed here (weighted dimensions + gating floors), never trusted to the model. `jobs` bounds how
/// many of the `samples` are generated concurrently (`1` = fully sequential).
///
/// A rubric may mix LLM-judged and deterministic dimensions (see [`crate::scorers`]). The
/// deterministic ones are checked locally, once, at zero tokens and zero cost, and are neither shown
/// to the model nor requested from it; they then flow through weighting, floors and the overall
/// exactly like an LLM dimension. An all-deterministic rubric makes **no provider call at all**.
#[allow(clippy::too_many_arguments)]
pub fn run_rubric_judge(
    cfg: &EngineConfig,
    provider: &str,
    model: &str,
    rubric: &Rubric,
    input: &str,
    expected: Option<&str>,
    output: &str,
    samples: u32,
    jobs: usize,
) -> Result<RubricOutcome> {
    run_rubric_judge_accounted(
        cfg, provider, model, rubric, input, expected, output, samples, jobs,
    )
    .map_err(|f| f.error)
}

/// [`run_rubric_judge`] whose failure carries the [`Spend`](spend::Spend) of the calls already made
/// and a [`FailKind`](spend::FailKind), so a caller totalling a run's cost does not lose the
/// tokens a failed case burned. The sandbox is run-scoped config, so an `exec` rubric works through
/// this entry once the operator has configured one; without it, evaluation refuses by name.
#[allow(clippy::too_many_arguments)]
pub fn run_rubric_judge_accounted(
    cfg: &EngineConfig,
    provider: &str,
    model: &str,
    rubric: &Rubric,
    input: &str,
    expected: Option<&str>,
    output: &str,
    samples: u32,
    jobs: usize,
) -> std::result::Result<RubricOutcome, Failed> {
    let sandbox = cfg
        .sandbox
        .as_deref()
        .map(|r| r as &dyn crate::sandbox::SandboxRunner);
    run_rubric_judge_sandboxed(
        cfg, provider, model, rubric, input, expected, output, samples, jobs, sandbox,
    )
}

/// [`run_rubric_judge`] with a sandbox available, so a rubric may carry `exec` dimensions.
///
/// Additive rather than a new parameter on the original: every existing caller judges rubrics that
/// cannot need a sandbox, and `exec` is refused loudly when one is absent rather than skipped.
/// Callers should run [`crate::sandbox::preflight`] **once per run** before the first case.
#[allow(clippy::too_many_arguments)]
pub fn run_rubric_judge_sandboxed(
    cfg: &EngineConfig,
    provider: &str,
    model: &str,
    rubric: &Rubric,
    input: &str,
    expected: Option<&str>,
    output: &str,
    samples: u32,
    jobs: usize,
    exec: Option<&dyn crate::sandbox::SandboxRunner>,
) -> std::result::Result<RubricOutcome, Failed> {
    let case = Case {
        input,
        expected,
        output,
        evidence: None,
    };
    judge_case(cfg, provider, model, rubric, &case, samples, jobs, exec)
}

/// [`run_rubric_judge`] for a case that carries **evidence passages** (what the system under test
/// was given to answer from), so the rubric may carry a `grounding` dimension.
///
/// Additive, like [`run_rubric_judge_sandboxed`]: no existing caller has evidence, and a `grounding`
/// dimension judged through any other entry point is refused by name rather than scored. Each passage
/// is fenced separately; an empty slice is legitimate evidence (retrieval found nothing), under which
/// every claim is unsupported.
#[allow(clippy::too_many_arguments)]
pub fn run_rubric_judge_with_evidence(
    cfg: &EngineConfig,
    provider: &str,
    model: &str,
    rubric: &Rubric,
    input: &str,
    expected: Option<&str>,
    output: &str,
    evidence: &[String],
    samples: u32,
    jobs: usize,
) -> Result<RubricOutcome> {
    let sandbox = cfg
        .sandbox
        .as_deref()
        .map(|r| r as &dyn crate::sandbox::SandboxRunner);
    let case = Case {
        input,
        expected,
        output,
        evidence: Some(evidence),
    };
    judge_case(cfg, provider, model, rubric, &case, samples, jobs, sandbox).map_err(|f| f.error)
}

/// One judged case's text.
struct Case<'a> {
    input: &'a str,
    expected: Option<&'a str>,
    output: &'a str,
    evidence: Option<&'a [String]>,
}

#[allow(clippy::too_many_arguments)]
fn judge_case(
    cfg: &EngineConfig,
    provider: &str,
    model: &str,
    rubric: &Rubric,
    case: &Case<'_>,
    samples: u32,
    jobs: usize,
    exec: Option<&dyn crate::sandbox::SandboxRunner>,
) -> std::result::Result<RubricOutcome, Failed> {
    // Refused before the sandbox or any model spends anything.
    grounding::grounding_dim(rubric, case.evidence.is_some())?;
    let det = scorers::evaluate_all(rubric, case.expected, case.output, exec)?;
    // The prompt is built even for an all-deterministic rubric: it is where the fence inspects the
    // candidate, so "this content tried to imitate a judge boundary" stays a reportable fact whether
    // or not a model ends up seeing it. `judge_grounded_with` decides whether to send it.
    let (expected, output) = view::judged(rubric, case.expected, case.output);
    let prompt = build_rubric_prompt(rubric, case.input, expected.as_deref(), &output);
    let gen = provider_gen(cfg, provider, model, build_rubric_schema(rubric), samples);
    let decompose = provider_gen(
        cfg,
        provider,
        model,
        crate::prompts::grounding::decompose_schema(),
        samples,
    );
    let verify = provider_gen(
        cfg,
        provider,
        model,
        crate::prompts::grounding::verify_schema(),
        samples,
    );
    let g = case.evidence.map(|evidence| Grounding {
        output: case.output,
        evidence,
        decompose: &decompose,
        verify: &verify,
    });
    judge_grounded_with(
        &gen,
        rubric,
        &prompt,
        model,
        samples,
        jobs,
        &det,
        g.as_ref(),
    )
}

/// Fold every sample's fence signal (repair re-asks can raise their own) with the prompt's.
fn any_injection(prompt: &Prompt, results: &[Parsed<SampleDims>]) -> bool {
    prompt.injection_suspected || results.iter().any(|r| r.injection_suspected)
}

/// Core of the rubric judge: drive `samples` generations through `gen` (each with a one-shot repair),
/// then aggregate together with the already-computed deterministic dimensions `det`. Split from
/// [`run_rubric_judge`] so a fake [`Generator`] can exercise the scoring math without live calls.
/// Samples are generated by index — up to `jobs` concurrently — and aggregated deterministically in
/// index order, so `jobs == 1` and `jobs == k` are byte-identical. A rubric with no LLM dimension
/// runs `k = 0` samples: the generator is never called, and no tokens are spent.
#[cfg(test)]
fn judge_with(
    gen: &impl Generator,
    rubric: &Rubric,
    prompt: &Prompt,
    model: &str,
    samples: u32,
    jobs: usize,
    det: &[DetScore],
) -> Result<RubricOutcome> {
    judge_grounded_with(gen, rubric, prompt, model, samples, jobs, det, None).map_err(|f| f.error)
}

/// [`judge_with`] for a case that may carry evidence. A `grounding` dimension without it is refused.
/// Its decompose/verify calls fold into each sample, so it is sampled, weighted, floored and spread
/// into `agreement` exactly like an `llm` dimension.
#[allow(clippy::too_many_arguments)]
fn judge_grounded_with(
    gen: &impl Generator,
    rubric: &Rubric,
    prompt: &Prompt,
    model: &str,
    samples: u32,
    jobs: usize,
    det: &[DetScore],
    grounding: Option<&Grounding<'_>>,
) -> std::result::Result<RubricOutcome, Failed> {
    let gdim = grounding::grounding_dim(rubric, grounding.is_some())?;
    // A deterministic floor already breached decides the case: no model call is made, and the
    // model-judged dimensions are skipped rather than scored.
    let screened = screen::breached_floor(rubric, det);
    let k = if screened.is_none() && (scorers::has_llm_dims(rubric) || gdim.is_some()) {
        samples.max(1) as usize
    } else {
        0
    };
    let results = pool::parallel_map(k, jobs, |i| {
        grounding::sample(gen, rubric, &prompt.text, i, gdim.zip(grounding))
    });
    // One dead call fails the case, but the samples that finished were billed: fold every sample's
    // spend (the failed one's own partial spend included) into the error rather than dropping it.
    let mut lost = spend::Spend::default();
    let mut first: Option<Failed> = None;
    let mut done = Vec::with_capacity(k);
    for r in results {
        match r {
            Ok(pair) => {
                lost.add_parsed(&pair.0);
                done.push(pair);
            }
            Err(f) => {
                lost.add(&f.spend);
                first = first.or(Some(f));
            }
        }
    }
    if let Some(f) = first {
        return Err(Failed::new(f.error, f.kind, lost));
    }
    let (results, grounds): (Vec<Parsed<SampleDims>>, Vec<_>) = done.into_iter().unzip();
    let injection_suspected = any_injection(prompt, &results);
    // A case is only as reproducible as its least reproducible sample.
    let determinism = results
        .iter()
        .fold(Determinism::Exact, |acc, r| acc.weakest(r.determinism));
    let mut outcome = aggregate(&results, rubric, model, k as u32, det, screened.as_deref())?;
    // A skipped grounding dimension has no claims to detail; stamping it would invent a zero-claim cut.
    if let (Some(d), None) = (gdim, &screened) {
        grounding::stamp(&mut outcome, d, &grounds);
    }
    outcome.injection_suspected = injection_suspected;
    outcome.determinism = determinism;
    Ok(outcome)
}

pub(crate) mod aggregate;
pub(crate) mod batch;
pub(crate) mod freeform;
pub(crate) mod grounding;
pub(crate) mod screen;
pub(crate) mod spend;
mod view;

#[cfg(test)]
mod tests;
