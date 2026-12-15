//! Reducing one benchmark run scorecard to a publishable [`RunStat`].
//!
//! Everything here is a pure function over a `(Benchmark, BenchmarkRun)` pair: resolving the model
//! identity, deriving the coarse judge family, fingerprinting the rubric one-way, and reading the
//! rigor stamps out of the run report. The privacy shape lives in these derivations — a judge family
//! rather than a judge model, a hash rather than a rubric — so they are kept together and tested
//! together, apart from the endpoint that calls them ([`super::digest`]).

use serde_json::Value;
use sha2::{Digest, Sha256};

use lighttrack_core::{split_effort, task_type_from, Benchmark, BenchmarkRun, Effort, RunStat};

/// Reduce one `(Benchmark, run)` to a [`RunStat`], or `None` when it can't contribute (no known
/// provider/model, no quality, or no cases).
///
/// `rubric_version` is the generation of the benchmark's stored rubric, when the caller could
/// resolve one. See [`rubric_fingerprint_of`] for why it is part of the fingerprint.
pub(super) fn run_stat(
    bench: &Benchmark,
    run: &BenchmarkRun,
    rubric_version: Option<u32>,
) -> Option<RunStat> {
    let (provider, model) = provider_model(bench, run)?;
    let quality = run.mean_score?;
    if run.n_cases == 0 {
        return None;
    }
    // A run that recorded no pass rate does not join a bucket. The wire row has no way to say
    // "unknown" for it, and shipping 0.0 asserts that nothing passed, which the bucket would average
    // in as evidence (aggregate-only-digests: when a measure cannot be computed, ship its absence;
    // the row cannot, so the run stays home).
    let pass_rate = run.pass_rate?;
    let cost_per_case_usd = run.cost_usd / run.n_cases as f64;
    // A diverged run is excluded HERE, at the site, before it can join a bucket. A non-finite figure
    // serialises as JSON `null`, which the hub cannot read back into a number, so one bad run would
    // sink the whole push - healthy buckets included - as an opaque rejection. (The hub also refuses
    // non-finite entries in `sanitize::implausible`, but only for a body it could parse at all.)
    if !(quality.is_finite() && pass_rate.is_finite() && cost_per_case_usd.is_finite()) {
        return None;
    }
    Some(RunStat {
        provider,
        model,
        task_type: task_type_from(&bench.name, None),
        quality,
        pass_rate,
        cost_per_case_usd,
        n_cases: run.n_cases,
        p50_latency_ms: run.p50_latency_ms,
        p95_latency_ms: run.p95_latency_ms,
        judge_provider: judge_provider_of(&bench.judge_model),
        rubric_fingerprint: rubric_fingerprint_of(bench, rubric_version),
        determinism: run
            .report
            .get("determinism")
            .and_then(Value::as_str)
            .and_then(lighttrack_core::canon_determinism),
        dataset_frozen: run.report.get("dataset_frozen").and_then(Value::as_bool),
        dataset_version: run
            .report
            .get("dataset_version")
            .and_then(Value::as_u64)
            .map(|v| v.min(u32::MAX as u64) as u32),
        significance_tested: significance_tested_of(&run.report),
    })
}

/// Whether a run's verdict was **significance-tested**: the report carries a two-sided interval
/// (`ci95`) over at least two scored cases. `n < 2` has no spread, so its "interval" is a point
/// dressed up as one — that counts as untested, not as tested. `None` when the run predates the
/// significance annotation entirely (no `n` recorded), so an old run reads as *unknown* rather than
/// being libelled as sloppy.
fn significance_tested_of(report: &Value) -> Option<bool> {
    let n = report.get("n").and_then(Value::as_u64)?;
    let has_ci = report
        .get("ci95")
        .and_then(Value::as_array)
        .is_some_and(|a| a.len() == 2);
    Some(n >= 2 && has_ci)
}

/// Classify a benchmark's `judge_model` (`[provider/]model`) into a coarse judge family — provider
/// only (`anthropic|openai|google|…|unknown`), never the full model, to limit fingerprinting.
///
/// The rules are `lighttrack_core::judge_family` (M8): this used to be a fourth private copy of the
/// provider/model vocabulary, which is how the leaderboard's judge tag and the engine's
/// self-preference check could disagree about the same judge.
fn judge_provider_of(judge_model: &str) -> Option<String> {
    if judge_model.trim().is_empty() {
        return None;
    }
    Some(
        lighttrack_core::judge_family(judge_model)
            .as_str()
            .to_string(),
    )
}

/// A short, one-way fingerprint of a benchmark's rubric shape — 8 hex of SHA-256 over the
/// whitespace-normalized rubric definition, or over `(rubric_id, version)` when the benchmark cites
/// a stored rubric. Lets two instances tell whether they scored under the same rubric without either
/// revealing the rubric text. `None` when the benchmark carries no rubric at all.
///
/// The **version** is in the basis on purpose. A stored rubric can be superseded, and a superseding
/// version is a different measurement — comparing quality across an edit is comparing two different
/// instruments. Before rubrics carried a generation, two runs judged under materially different
/// criteria produced the *same* fingerprint and merged into one leaderboard bucket, which is a
/// silent apples-to-oranges merge in exactly the surface that exists to compare like with like.
///
/// The inline rubric text keeps precedence where present: it is the actual criteria the run used,
/// which is a stronger statement than an id.
fn rubric_fingerprint_of(bench: &Benchmark, version: Option<u32>) -> Option<String> {
    let basis = if !bench.rubric.trim().is_empty() {
        bench
            .rubric
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        let id = bench
            .rubric_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())?;
        // `v?` rather than a bare id, so a pre-versioning run (`None`) is distinguishable from a
        // known generation 1 rather than being asserted to be one.
        match version {
            Some(v) => format!("{id}@v{v}"),
            None => format!("{id}@v?"),
        }
    };
    let mut h = Sha256::new();
    h.update(basis.as_bytes());
    Some(
        h.finalize()
            .iter()
            .take(4)
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// Resolve the model identity from the compare-mode run report, else the benchmark's single target.
///
/// The provider is then **overridden by the run's endpoint identity when one was established**. The
/// declared string is what an operator typed; on a re-pointed OpenAI-compatible base it says
/// `openai` while a local runtime generated the tokens, and the hub admits any non-empty provider
/// name (`super::sanitize`), so nothing downstream would ever catch it. `aliases.rs` refuses to
/// merge `openrouter` into `anthropic` for exactly this reason — this is the same refusal one layer
/// down, where the identity was never declared in the first place.
fn provider_model(bench: &Benchmark, run: &BenchmarkRun) -> Option<(String, String)> {
    let from = |v: &Value| {
        let p = v
            .get("provider")
            .and_then(Value::as_str)?
            .trim()
            .to_string();
        let m = v.get("model").and_then(Value::as_str)?.trim().to_string();
        // The level this row generated at — compare mode writes `effort` on the run report, and the
        // older spelling carries it as an `@effort` suffix on the model spec.
        let e = v
            .get("effort")
            .and_then(Value::as_str)
            .and_then(Effort::parse);
        (!p.is_empty() && !m.is_empty()).then(|| (p, with_effort(m, e)))
    };
    let (provider, model) = from(&run.report).or_else(|| from(&bench.target))?;
    Some((endpoint_provider(&run.report).unwrap_or(provider), model))
}

/// The model identity a run contributes under, carrying the reasoning effort it ran at.
///
/// Two efforts of one model are two different products — different thinking, different price — and
/// the matrix exists to compare them (D21). A digest that published both under one `model` would
/// average a cheap configuration's quality into an expensive one's, and the merge key has no other
/// field to tell them apart. A model spec that already carries the suffix is left alone rather than
/// doubled.
fn with_effort(model: String, effort: Option<Effort>) -> String {
    match effort {
        Some(e) if split_effort(&model).1.is_none() => format!("{model}@{}", e.as_str()),
        _ => model,
    }
}

/// The provider id a probed endpoint contributes under, read off the run report the runner stamped.
/// `None` when no probe ran (every commercial provider at its documented address), when the record
/// is unreadable, or when it records an operator assertion — in each case the declared string
/// stands, which is the pre-existing behaviour.
fn endpoint_provider(report: &Value) -> Option<String> {
    serde_json::from_value::<lighttrack_core::EndpointIdentity>(
        report.get("endpoint_identity")?.clone(),
    )
    .ok()?
    .collective_provider()
}

#[cfg(test)]
mod tests {
    use super::*;
    use lighttrack_core::time::Timestamp;
    use serde_json::json;

    fn bench(name: &str, target: Value) -> Benchmark {
        Benchmark {
            id: "b1".into(),
            project_id: "p1".into(),
            name: name.into(),
            rubric: String::new(),
            judge_model: "haiku".into(),
            target,
            dataset_ref: None,
            rubric_id: None,
            dataset: vec![],
            baseline_score: None,
            use_case: None,
            created_at: Timestamp::now(),
        }
    }

    fn run(report: Value, mean: Option<f64>, cases: u32, cost: f64) -> BenchmarkRun {
        BenchmarkRun {
            id: "r1".into(),
            benchmark_id: "b1".into(),
            started_at: Timestamp::now(),
            finished_at: None,
            n_cases: cases,
            mean_score: mean,
            pass_rate: Some(0.8),
            cost_usd: cost,
            status: "compared".into(),
            p50_latency_ms: Some(700),
            p95_latency_ms: Some(1400),
            total_tokens: Some(1000),
            report,
        }
    }

    #[test]
    fn run_stat_reads_compare_report() {
        let b = bench("Nightly QA bench", Value::Null);
        let r = run(
            json!({"provider":"anthropic","model":"haiku"}),
            Some(0.82),
            20,
            0.4,
        );
        let s = run_stat(&b, &r, None).unwrap();
        assert_eq!(
            (s.provider.as_str(), s.model.as_str()),
            ("anthropic", "haiku")
        );
        assert_eq!(s.task_type, "qa");
        assert!((s.cost_per_case_usd - 0.02).abs() < 1e-9); // 0.4 / 20
    }

    /// A run with no recorded pass rate must not enter a bucket as a pass rate of zero.
    #[test]
    fn a_run_with_no_pass_rate_does_not_enter_a_bucket_as_zero() {
        let b = bench("QA bench", Value::Null);
        let id = json!({ "provider": "anthropic", "model": "haiku" });
        let mut unknown = run(id.clone(), Some(0.9), 10, 0.1);
        unknown.pass_rate = None;
        let mut known = run(id, Some(0.9), 10, 0.1);
        known.pass_rate = Some(1.0);
        let stats: Vec<_> = [&unknown, &known]
            .iter()
            .filter_map(|r| run_stat(&b, r, None))
            .collect();
        let (entries, _) = lighttrack_core::build_digest_counted(&stats, 1);
        assert_eq!(entries.len(), 1);
        assert!(
            (entries[0].pass_rate - 1.0).abs() < 1e-9,
            "got {}",
            entries[0].pass_rate
        );
    }

    #[test]
    fn run_stat_falls_back_to_target_then_skips() {
        // No report identity, but the benchmark's single target carries it.
        let b = bench("Summaries", json!({"provider":"openai","model":"gpt-x"}));
        let r = run(Value::Null, Some(0.7), 10, 0.1);
        let s = run_stat(&b, &r, None).unwrap();
        assert_eq!(s.model, "gpt-x");
        assert_eq!(s.task_type, "summarization");
        // No identity anywhere → skipped.
        let b2 = bench("x", Value::Null);
        assert!(run_stat(&b2, &run(Value::Null, Some(0.7), 10, 0.1), None).is_none());
        // No quality → skipped.
        assert!(run_stat(
            &b,
            &run(json!({"provider":"a","model":"m"}), None, 10, 0.1),
            None
        )
        .is_none());
    }

    #[test]
    fn run_stat_reads_rigor_out_of_the_run_report() {
        let b = bench("QA bench", Value::Null);
        let report = json!({
            "provider": "anthropic", "model": "haiku",
            "determinism": "exact", "dataset_frozen": true, "dataset_version": 3,
            "n": 20, "ci95": [0.78, 0.86],
        });
        let s = run_stat(&b, &run(report, Some(0.82), 20, 0.4), None).unwrap();
        assert_eq!(s.determinism.as_deref(), Some("exact"));
        assert_eq!(s.dataset_frozen, Some(true));
        assert_eq!(s.dataset_version, Some(3));
        assert_eq!(s.significance_tested, Some(true));
        // A run that predates the significance annotation is *unknown*, never libelled as untested.
        let bare = json!({ "provider": "anthropic", "model": "haiku" });
        let s = run_stat(&b, &run(bare, Some(0.82), 20, 0.4), None).unwrap();
        assert!(s.determinism.is_none());
        assert!(s.dataset_frozen.is_none());
        assert!(s.significance_tested.is_none());
    }

    #[test]
    fn significance_needs_an_interval_over_more_than_one_case() {
        // n=1 has no spread: its "interval" is a point dressed up as one.
        assert_eq!(
            significance_tested_of(&json!({ "n": 1, "ci95": [0.8, 0.8] })),
            Some(false)
        );
        assert_eq!(
            significance_tested_of(&json!({ "n": 20 })),
            Some(false),
            "no interval recorded"
        );
        assert_eq!(
            significance_tested_of(&json!({ "n": 20, "ci95": [0.7, 0.9] })),
            Some(true)
        );
        assert_eq!(
            significance_tested_of(&json!({})),
            None,
            "unrecorded ≠ untested"
        );
    }

    /// The measure, as a test. Two operators benchmark "their local setup" through a re-pointed
    /// `LIGHTTRACK_OPENAI_BASE`; both runs declare `provider: "openai"` because that is the code
    /// path they took. Before the probe, both contributed under `openai` — one merged row, pooled
    /// and winsorized and given a confidence interval, over two different programs, sitting in a
    /// *named vendor's* row. After it, each is keyed on what actually answered.
    #[test]
    fn an_established_endpoint_identity_outranks_the_declared_provider() {
        let b = bench("Local QA bench", Value::Null);
        let declared = json!({ "provider": "openai", "model": "qwen3-8b" });
        // Before: the operator's string is the whole identity.
        let before = run_stat(&b, &run(declared.clone(), Some(0.7), 40, 0.0), None).unwrap();
        assert_eq!(before.provider, "openai");

        let with_identity = |runtime: &str| {
            let mut r = declared.clone();
            r["endpoint_identity"] = json!({
                "endpoint": { "kind": "runtime", "name": runtime },
                "evidence": "native-route",
                "probed_on": "2026-09-03",
            });
            run_stat(&b, &run(r, Some(0.7), 40, 0.0), None).unwrap()
        };
        assert_eq!(with_identity("ollama").provider, "self-hosted.ollama");
        assert_eq!(with_identity("vllm").provider, "self-hosted.vllm");
        // …and neither can be confused with the vendor whose name the run declared.
        assert_ne!(with_identity("ollama").provider, before.provider);
        // The model identity is untouched: this layer never loosens `aliases.rs`.
        assert_eq!(with_identity("ollama").model, "qwen3-8b");
    }

    #[test]
    fn an_unresolvable_endpoint_is_marked_rather_than_named() {
        let b = bench("Local QA bench", Value::Null);
        let stamped = |identity: Value| {
            let mut r = json!({ "provider": "openai", "model": "m" });
            r["endpoint_identity"] = identity;
            run_stat(&b, &run(r, Some(0.7), 10, 0.0), None)
                .unwrap()
                .provider
        };
        // A proxy fronting several runtimes is not a runtime; naming it would manufacture confidence.
        assert_eq!(
            stamped(json!({
                "endpoint": { "kind": "multiplexed", "name": "litellm" },
                "evidence": "native-route", "probed_on": "2026-09-03"
            })),
            "self-hosted.unresolved"
        );
        assert_eq!(
            stamped(json!({
                "endpoint": { "kind": "unrecognized" },
                "evidence": "no-evidence", "probed_on": "2026-09-03"
            })),
            "self-hosted.unrecognized"
        );
        // An explicit operator assertion, and a record we cannot read, both leave the string alone.
        assert_eq!(
            stamped(json!({
                "endpoint": { "kind": "unrecognized" },
                "evidence": "operator-asserted", "probed_on": ""
            })),
            "openai"
        );
        assert_eq!(stamped(json!({ "garbage": true })), "openai");
    }

    /// **The effort axis reaches the leaderboard.** A matrix's whole question is whether the
    /// expensive level is worth it; before this, both rows contributed as the same `model` and the
    /// hub averaged the answer away.
    #[test]
    fn two_efforts_of_one_model_contribute_as_two_rows() {
        let b = bench("QA bench", Value::Null);
        let stat = |effort: Value| {
            let mut report = json!({ "provider": "anthropic", "model": "claude-opus-5" });
            report["effort"] = effort;
            run_stat(&b, &run(report, Some(0.8), 10, 0.1), None)
                .unwrap()
                .model
        };
        assert_eq!(stat(json!("low")), "claude-opus-5@low");
        assert_eq!(stat(json!("xhigh")), "claude-opus-5@xhigh");
        assert_ne!(stat(json!("low")), stat(json!("xhigh")));
        // A target that declared no level ran at the provider's default — a different fact from any
        // named level, and it keeps the bare model identity it always had.
        assert_eq!(stat(Value::Null), "claude-opus-5");
        // A level this ladder does not name is not smuggled onto the key.
        assert_eq!(stat(json!("turbo")), "claude-opus-5");
    }

    /// The older spelling — the level suffixed onto the model spec — is already on the key and must
    /// not be doubled.
    #[test]
    fn an_effort_already_on_the_model_spec_is_not_doubled() {
        let b = bench("QA bench", Value::Null);
        let report = json!({ "provider": "anthropic", "model": "opus@xhigh", "effort": "xhigh" });
        let s = run_stat(&b, &run(report, Some(0.8), 10, 0.1), None).unwrap();
        assert_eq!(s.model, "opus@xhigh");
    }

    #[test]
    fn judge_provider_classification() {
        assert_eq!(
            judge_provider_of("anthropic/claude-haiku-4-5").as_deref(),
            Some("anthropic")
        );
        assert_eq!(judge_provider_of("haiku").as_deref(), Some("anthropic"));
        assert_eq!(judge_provider_of("gpt-4o").as_deref(), Some("openai"));
        assert_eq!(
            judge_provider_of("openai/o3-mini").as_deref(),
            Some("openai")
        );
        assert_eq!(
            judge_provider_of("gemini-1.5-pro").as_deref(),
            Some("google")
        );
        assert_eq!(
            judge_provider_of("some-local-llm").as_deref(),
            Some("unknown")
        );
        assert_eq!(judge_provider_of("  "), None);
    }

    /// Finiteness at the site, before the digest exists (federated-client-contracts /
    /// delta-or-absolute-exchange). A diverged run whose score is non-finite serialises as JSON
    /// `null`, which the hub cannot read back into a number: one bad run would fail the WHOLE
    /// push, healthy buckets included, as an opaque rejection rather than a typed site-side skip.
    #[test]
    fn a_non_finite_run_never_reaches_the_digest_and_cannot_sink_the_push() {
        let b = bench("QA bench", Value::Null);
        let id = json!({ "provider": "anthropic", "model": "haiku" });
        let mut bad = run(id.clone(), Some(f64::NAN), 20, 0.4);
        bad.id = "r-bad".into();
        let mut bad_pass = run(id.clone(), Some(0.8), 20, 0.4);
        bad_pass.pass_rate = Some(f64::INFINITY);
        let good = run(id, Some(0.82), 20, 0.4);
        let stats: Vec<_> = [&bad, &bad_pass, &good]
            .iter()
            .filter_map(|r| run_stat(&b, r, None))
            .collect();
        assert_eq!(stats.len(), 1, "only the finite run may be admitted");
        let (entries, _) = lighttrack_core::build_digest_counted(&stats, 1);
        let digest = lighttrack_core::CollectiveDigest {
            schema_version: 3,
            contributor_id: "x".into(),
            generated_at: Timestamp::now(),
            min_cases: 1,
            projects_included: 1,
            projects_excluded: 0,
            buckets_withheld: 0,
            entries,
        };
        let wire = serde_json::to_string(&digest).unwrap();
        serde_json::from_str::<lighttrack_core::CollectiveDigest>(&wire)
            .expect("the hub must be able to read back what the site sent");
    }
}
