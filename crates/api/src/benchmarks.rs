//! Benchmarks (Phase 3.5) — definitions, runs, and the comparison target matrix.

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use lighttrack_core::time::Timestamp;
use serde::{Deserialize, Serialize};

use lighttrack_core::{new_id, BenchTarget, Benchmark, BenchmarkRun, JudgeTrustVerdict};

use crate::alerts::BenchRunAlert;
use crate::auth::Principal;
use crate::benchmarks_target::{ensure_prompt_refs_exist, validate_target_matrix_for};
use crate::difficulty_input::StatedCase;
use crate::error::ApiError;
use crate::guards::{authenticate, ensure_can_admin, resolve_read_project};
use crate::judges;
use crate::state::{spawn_db, AppState};

#[derive(Deserialize)]
pub(crate) struct CreateBenchmarkReq {
    name: String,
    /// Freeform rubric text (single-score mode); optional when `rubric_id` is set.
    #[serde(default)]
    rubric: String,
    #[serde(default = "default_judge_model")]
    judge_model: String,
    #[serde(default)]
    target: serde_json::Value,
    /// Comparison matrix: generate candidate outputs from each of these targets (Phase 3.6e).
    #[serde(default)]
    targets: Vec<BenchTarget>,
    /// Inline cases. Each case's `difficulty` stays raw until [`create_benchmark`] has had the
    /// chance to refuse a rung this ladder does not name — see [`crate::difficulty_input`].
    #[serde(default)]
    dataset: Vec<StatedCase>,
    /// Reference a stored dataset by id instead of (or in addition to) an inline dataset.
    #[serde(default)]
    dataset_ref: Option<String>,
    /// Optional structured rubric (id) for per-dimension judging.
    #[serde(default)]
    rubric_id: Option<String>,
    #[serde(default)]
    baseline_score: Option<f64>,
    /// Opt-in recurrence: when set (> 0), `lt-runner serve` re-runs this benchmark roughly every
    /// this many seconds, turning it into continuous quality monitoring. Unset = one-shot (runs only
    /// on manual enqueue or a prompt-version cut). Carried inside `target` — see [`embed_recurrence`].
    #[serde(default)]
    schedule_interval_secs: Option<u64>,
    /// Opt-in failure mining: the dataset **name** failing verdicts under this benchmark append to
    /// (M24). Carried inside `target` under [`lighttrack_core::REGRESSION_DATASET_KEY`], which the
    /// host writes — a caller that sends the key itself is refused, because a policy the product
    /// reads out of caller-authored free-form JSON is a policy anyone can set by accident.
    #[serde(default)]
    regression_dataset: Option<String>,
    /// The key of the declared use case this benchmark certifies. Checked against the project's
    /// registry: an unknown key is a 400 naming the declared ones. Absent stays allowed.
    #[serde(default)]
    use_case: Option<String>,
}

/// Judging is the one call in this product whose quality *is* the product, and it is deliberately
/// unbudgeted (D4). Measured on a 12-item golden set with a 3-dimension rubric, a small judge was the
/// worst on every axis that matters: it compressed good and bad answers toward the middle (0.80 vs
/// 0.35, against opus@xhigh's 0.95 vs 0.32), correlated worst with the human labels (0.745 vs 0.844),
/// and scored a genuinely good answer below the pass threshold. Default to the strong judge and let
/// an operator trade down explicitly.
///
/// Note the standing caveat: prefer a judge family *different* from the generator you are grading, or
/// self-preference bias creeps into the verdict.
fn default_judge_model() -> String {
    "opus@xhigh".to_string()
}

use lighttrack_core::{reserved_target_keys_in, RECURRENCE_KEY, REGRESSION_DATASET_KEY};

/// Refuse a caller-supplied key this product has reserved inside `target`, and name the field to
/// send instead.
///
/// `target` is documented free-form, so every name in it is a caller's until the product takes
/// one. Two are taken already ([`lighttrack_core::RESERVED_TARGET_KEYS`]) and both are read as
/// *policy*: a number under the recurrence key becomes a schedule row on the next boot, and the
/// regression key redirects every failing verdict into a dataset by name. Neither reading asks who
/// wrote the key, so before this door a caller's own note under one of those names bought them a
/// policy they never requested — and a caller who had been keeping notes under a name the product
/// had not taken yet was captured by the release that took it. The refusal is the reservation: an
/// accepted key is a released key, whatever the field's documentation calls it.
fn reject_reserved_target_keys(target: &serde_json::Value) -> Result<(), String> {
    let taken = reserved_target_keys_in(target);
    if taken.is_empty() {
        return Ok(());
    }
    let names = taken
        .iter()
        .map(|k| format!("`{k}`"))
        .collect::<Vec<_>>()
        .join(", ");
    let fields = taken
        .iter()
        .map(|k| match *k {
            RECURRENCE_KEY => "`schedule_interval_secs`",
            REGRESSION_DATASET_KEY => "`regression_dataset`",
            // Track residue (M32): not a field of this request at all — a replay benchmark is
            // registered by its own door.
            lighttrack_core::REPLAY_KEY => "`POST /v1/replays`, which registers a replay benchmark",
            other => other,
        })
        .collect::<Vec<_>>()
        .join(", ");
    let is_are = if taken.len() == 1 {
        "that key is"
    } else {
        "those keys are"
    };
    Err(format!(
        "`target` may not carry {names}: {is_are} reserved to the benchmark itself. Send the \
         matching request field instead ({fields}), and keep your own keys under any other name."
    ))
}

/// Fold a host-owned reserved key into the stored `target`. A reserved key needs an object (or
/// empty) target; a comparison-matrix target is a JSON array with no room for a sibling key, so
/// that combination is a hard 400 rather than a silent drop (a matrix benchmark simply can't
/// recur, or mine its failures, in v1).
fn embed_reserved(
    target: serde_json::Value,
    key: &str,
    value: serde_json::Value,
) -> Result<serde_json::Value, String> {
    match target {
        serde_json::Value::Null => Ok(serde_json::json!({ key: value })),
        serde_json::Value::Object(mut m) => {
            m.insert(key.to_string(), value);
            Ok(serde_json::Value::Object(m))
        }
        serde_json::Value::Array(_) => Err(format!(
            "{key} is not supported for a comparison-matrix benchmark (an array \
             `target`/`targets`); use a single-target, rubric, or simple benchmark"
        )),
        _ => Err(format!("{key} requires an object or empty `target`")),
    }
}

/// Fold an opt-in recurrence interval into the stored `target`.
fn embed_recurrence(target: serde_json::Value, secs: u64) -> Result<serde_json::Value, String> {
    embed_reserved(target, RECURRENCE_KEY, serde_json::json!(secs))
}

pub(crate) async fn create_benchmark(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(pid): Path<String>,
    Json(req): Json<CreateBenchmarkReq>,
) -> Result<Json<Benchmark>, ApiError> {
    ensure_can_admin(&authenticate(&st, &headers).await?)?;
    // Every run's mean is normalized to 0..=1 (score / max), so a baseline outside that range can
    // never be met or is met trivially: `80` (a percentage typo) would fail every run forever and
    // read as a real regression in CI.
    if let Some(b) = req.baseline_score {
        if !(0.0..=1.0).contains(&b) || b.is_nan() {
            return Err(ApiError::bad_request(format!(
                "baseline_score must be within 0.0..=1.0 (run means are normalized); got {b}"
            )));
        }
    }
    // Every inline case is graded before anything is written, and one bad rung refuses the whole
    // request. Dropping just the offending case would be worse than the bug it replaces: the
    // benchmark would exist, 8 of its 18 cases would be silently ungraded, and the per-tier report
    // would divide by a bucket nobody put anything in. The index is named because "which one" is
    // the operator's next question when a dataset has eighteen cases in it.
    let mut dataset = Vec::with_capacity(req.dataset.len());
    for (i, stated) in req.dataset.into_iter().enumerate() {
        let case = stated
            .into_case()
            .map_err(|e| ApiError::bad_request(format!("dataset case {i}: {e}")))?;
        // Track residue (M32): a case's literal `env` reaches the sandbox its `exec` check runs
        // in, so its names answer to the rule a rubric's `check.env` does, at the same moment.
        // Its `ref` is handed to git by an agent target, so it is a ref and never an option.
        if let Some(env) = &case.env {
            lighttrack_core::case_env::validate_case_env(env)
                .map_err(|e| ApiError::bad_request(format!("dataset case {i}: {e}")))?;
        }
        if let Some(r) = &case.git_ref {
            lighttrack_core::agent_target::validate_git_ref("ref", r)
                .map_err(|e| ApiError::bad_request(format!("dataset case {i}: {e}")))?;
        }
        dataset.push(case);
    }
    // The target matrix (if any) is stored in the `target` field as a JSON array. A typed `targets`
    // deserialized, but that is not the same as being *runnable*: an `Http` target's URL and a
    // `prompt_ref`'s name are both refusable facts, and both go through the same door.
    let target = if req.targets.is_empty() {
        req.target
    } else {
        serde_json::to_value(&req.targets).unwrap_or(serde_json::Value::Null)
    };
    let parsed = validate_target_matrix_for(&target, &st.boot).map_err(ApiError::bad_request)?;
    ensure_prompt_refs_exist(&st, &pid, &parsed).await?;
    // The keys this product has taken out of `target` are refused here, before anything reads them
    // as policy: a reserved name a caller may write is a released name, and the product's next
    // reservation would capture whatever callers keep under it.
    reject_reserved_target_keys(&target).map_err(ApiError::bad_request)?;
    // Opt-in recurrence rides inside `target` (no schema/column change); reject the one combination
    // it can't carry (a comparison matrix) up front.
    let target = match req.schedule_interval_secs.filter(|s| *s > 0) {
        Some(secs) => embed_recurrence(target, secs).map_err(ApiError::bad_request)?,
        None => target,
    };
    // Failure mining rides in `target` the same way, and is written by the host for the same
    // reason: the runner reads this name as the dataset it appends failing verdicts to.
    let target = match req
        .regression_dataset
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
    {
        Some(name) => embed_reserved(target, REGRESSION_DATASET_KEY, serde_json::json!(name))
            .map_err(ApiError::bad_request)?,
        None => target,
    };
    let use_case = req
        .use_case
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(str::to_string);
    if let Some(key) = &use_case {
        crate::use_case_evidence::ensure_declared(&st, &pid, key).await?;
    }
    let b = Benchmark {
        id: new_id(),
        project_id: pid,
        name: req.name,
        rubric: req.rubric,
        judge_model: req.judge_model,
        target,
        dataset_ref: req.dataset_ref,
        dataset,
        rubric_id: req.rubric_id,
        baseline_score: req.baseline_score,
        use_case,
        created_at: Timestamp::now(),
    };
    let store = st.store.clone();
    let b2 = b.clone();
    spawn_db(move || store.create_benchmark(&b2)).await?;
    Ok(Json(b))
}

pub(crate) async fn list_benchmarks(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(pid): Path<String>,
) -> Result<Json<Vec<Benchmark>>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    resolve_read_project(&p, Some(&pid))?;
    let store = st.store.clone();
    let v = spawn_db(move || store.list_benchmarks(&pid)).await?;
    Ok(Json(v))
}

/// Fetch a benchmark **in the caller's scope** (M17).
///
/// The authorization is the read: a project key's query carries `project_id`, so another project's
/// benchmark is not found rather than found-and-refused. The 403 this replaced confirmed that the
/// id existed, which is the cross-tenant existence oracle D13 removed for traces.
pub(crate) async fn load_benchmark_authorized(
    st: &AppState,
    p: &Principal,
    id: &str,
) -> Result<Benchmark, ApiError> {
    let store = st.store.clone();
    let id2 = id.to_string();
    let sc = p.scope_owned();
    spawn_db(move || store.get_benchmark(sc.as_deref().into(), &id2))
        .await?
        .ok_or_else(|| ApiError::not_found(format!("benchmark '{id}' not found")))
}

pub(crate) async fn get_benchmark(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Benchmark>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    Ok(Json(load_benchmark_authorized(&st, &p, &id).await?))
}

pub(crate) async fn list_benchmark_runs(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Vec<BenchmarkRun>>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    load_benchmark_authorized(&st, &p, &id).await?; // 404s a foreign benchmark
    let store = st.store.clone();
    let sc = p.scope_owned();
    let runs = spawn_db(move || store.list_benchmark_runs(sc.as_deref().into(), &id)).await?;
    Ok(Json(runs))
}

pub(crate) async fn post_benchmark_run(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(run): Json<BenchmarkRun>,
) -> Result<Json<BenchmarkRun>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    // The one benchmark *write* a project key can reach, so it is the one that needs `manage`:
    // recording a run is what moves a gate, and an ingest/read key must not be able to.
    crate::auth_scopes::ensure_scope(&p, lighttrack_core::Scope::Manage)?;
    let bench = load_benchmark_authorized(&st, &p, &run.benchmark_id).await?; // authorize via the benchmark
    let store = st.store.clone();
    let run2 = run.clone();
    spawn_db(move || store.create_benchmark_run(&run2)).await?;
    // Best-effort completion webhook (off the request path, cooldown-deduped) so a CI gate / dashboard
    // learns a run finished with its honest status.
    st.alerts.notify_bench_run(BenchRunAlert {
        project_id: Some(bench.project_id.clone()).filter(|p| !p.is_empty()),
        benchmark: run.benchmark_id.clone(),
        run_id: run.id.clone(),
        status: run.status.clone(),
        mean: run.mean_score,
        baseline: bench.baseline_score,
    });
    Ok(Json(run))
}

/// Machine-readable CI-gate verdict for a benchmark, from its latest finished run. `status` is
/// `pass | regressed | no_baseline | no_runs | partial` — `partial` is a run the cost ceiling or an
/// operator cut short, whose mean covers only what was reached: unverified, never green. Consumers
/// (a pipeline step, a dashboard badge) branch on `status`; `run_id`/`mean`/`baseline`/`n` give the
/// supporting numbers, and `caveat` names the condition that made a floor verdict
/// inapplicable when one did.
#[derive(Debug, Serialize, PartialEq)]
pub(crate) struct GateResponse {
    status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    run_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mean: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    baseline: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    n: Option<u64>,
    /// Why the stored baseline could not be compared against. Present only when the predicate
    /// below refused the floor, so an operator reads *which* condition expired rather than
    /// hunting for a baseline that is sitting right there.
    #[serde(skip_serializing_if = "Option::is_none")]
    caveat: Option<String>,
    /// Whether the judge behind this verdict has ever been checked against a human, for the rubric
    /// it judged under (M11). A green `status` from an `unknown` judge is a badge that means "the
    /// judge said so" and nothing about whether the judge is worth believing, so the gate reports
    /// both rather than making a caller ask a second question.
    #[serde(skip_serializing_if = "Option::is_none")]
    judge_trust: Option<JudgeTrustVerdict>,
}

/// Why a stored baseline cannot be compared against the run that was scored, or `None` when the
/// comparison holds.
///
/// A baseline is not a constant — it is a measurement, and it carries the conditions it was taken
/// under. `stamp_pins` records those conditions on every *run* (`judge_model`, `dataset_ref`, and
/// the dataset's frozen state and version); the baseline is a bare scalar in the benchmark row and
/// records none of them. So this gate may only rest a floor verdict on conditions it can actually
/// read off the run, and there are **two** of them: the case set was allowed to move, and the
/// instrument that produced the score was allowed to move.
///
/// An unfrozen dataset means the cases could have changed between the moment the baseline was
/// established and the moment this run was scored. The two numbers are then means over different
/// populations, and subtracting them is arithmetic without a claim behind it. That is not a
/// regression and it is not a pass; it is the *unverified* lane the exit-code contract already
/// carries (`EXIT_NO_BASELINE`, deliberately distinct from `EXIT_REGRESSED` so CI can warn rather
/// than hard-fail).
///
/// A moved judge or rubric is the same defect reached through the instrument instead of through
/// the population, and it is the one this predicate used to miss: see [`instrument_moved`].
pub(crate) fn baseline_not_comparable(run: &BenchmarkRun, bench: &Benchmark) -> Option<String> {
    match run.report.get("dataset_frozen") {
        Some(serde_json::Value::Bool(false)) => {
            let v = run
                .report
                .get("dataset_version")
                .and_then(serde_json::Value::as_i64);
            Some(match v {
                Some(v) => format!(
                    "baseline not comparable: this run scored an UNFROZEN dataset (version {v}), \
                     so its case set may differ from the one the baseline was established on; \
                     freeze the dataset and re-establish the baseline"
                ),
                None => {
                    "baseline not comparable: this run scored an UNFROZEN dataset, so its case \
                     set may differ from the one the baseline was established on; freeze the \
                     dataset and re-establish the baseline"
                        .into()
                }
            })
        }
        _ => instrument_moved(run, bench),
    }
}

/// The second condition a floor verdict rests on: the run was scored by the instrument the
/// benchmark still names.
///
/// `stamp_pins` freezes the judge model and the rubric that produced a run's score **into that
/// run's report**. The benchmark row carries the ones it uses *now*, and switching either leaves
/// the stored baseline untouched — so the next gate read subtracts a number one judge produced
/// from a number a different judge produced and calls the difference a regression, or, worse,
/// calls it a pass. The run and the baseline are then two configurations, and the verdict belongs
/// to neither.
///
/// **Absence is not disagreement.** A run from before the pin existed records no judge and no
/// rubric; reading that silence as drift would retire every legacy verdict at once, which is the
/// same over-refusal the unfrozen-dataset predicate avoids by treating a missing flag as "nothing
/// says the cases moved".
pub(crate) fn instrument_moved(run: &BenchmarkRun, bench: &Benchmark) -> Option<String> {
    let pinned = |k: &str| run.report.get(k).and_then(serde_json::Value::as_str);
    if let Some(judge) = pinned("judge_model") {
        if judge != bench.judge_model {
            return Some(format!(
                "baseline not comparable: this run was scored by judge '{judge}', and the benchmark now judges with '{}', so its mean and the stored baseline came out of different instruments; re-establish the baseline under the current judge",
                bench.judge_model
            ));
        }
    }
    match (pinned("rubric_id"), bench.rubric_id.as_deref()) {
        (Some(r), Some(current)) if r != current => Some(format!(
            "baseline not comparable: this run was scored under rubric '{r}', and the benchmark now scores under '{current}', so its mean and the stored baseline were measured on different dimensions; re-establish the baseline under the current rubric"
        )),
        _ => None,
    }
}

/// Decide the gate verdict from a benchmark's runs (newest-first, as the store returns them) and the
/// benchmark itself. Uses the latest *finished* run's honest status (Direction 1/2); legacy runs that
/// predate the honest-status work fall back to a scalar mean-vs-baseline compare. `n` prefers the
/// report's significance `n`, else `n_cases`.
///
/// Takes the whole `Benchmark` rather than its `baseline_score` because the conditions a floor
/// verdict depends on live beside the number, and narrowing to `Option<f64>` at this boundary threw
/// them away while the caller was still holding them.
pub(crate) fn decide_gate(
    runs: &[BenchmarkRun],
    bench: &Benchmark,
    judge_trust: Option<JudgeTrustVerdict>,
) -> GateResponse {
    let baseline = bench.baseline_score;
    // A targeted re-run (`cases`) measured a chosen subset. It is skipped rather than read: it must
    // neither become the verdict nor stand in front of the whole run that is one (track residue).
    let whole =
        |r: &&BenchmarkRun| r.finished_at.is_some() && !lighttrack_core::is_targeted_run(&r.report);
    let Some(run) = runs.iter().find(whole) else {
        return GateResponse {
            status: "no_runs".into(),
            run_id: None,
            mean: None,
            baseline,
            n: None,
            caveat: None,
            judge_trust,
        };
    };
    let status = match run.status.as_str() {
        "passed" => "pass",
        "regressed" => "regressed",
        "no_baseline" => "no_baseline",
        // A run the operator's cost ceiling cut short (or refused to start) judged only part of its
        // dataset. Its mean is a mean over whatever the money reached, so it is UNVERIFIED — it must
        // never fall through to the scalar compare below and come back out as `pass`.
        "partial" | "aborted" | "cancelled" => "partial",
        // Legacy status (e.g. "completed"/"compared") → scalar compare of mean vs baseline.
        _ => match (run.mean_score, baseline) {
            (Some(m), Some(b)) if m + 1e-9 < b => "regressed",
            (Some(_), Some(_)) => "pass",
            _ => "no_baseline",
        },
    };
    // The predicate runs on the verdicts that actually rest on the baseline. `no_baseline`,
    // `no_runs` and `partial` never consulted it, so there is nothing to refuse and no caveat to
    // add — re-labelling them would replace one honest unverified state with another and lose why.
    let (status, caveat) = match status {
        "pass" | "regressed" => match baseline.and_then(|_| baseline_not_comparable(run, bench)) {
            Some(why) => ("no_baseline", Some(why)),
            None => (status, None),
        },
        _ => (status, None),
    };
    let n = run
        .report
        .get("n")
        .and_then(serde_json::Value::as_u64)
        .or(Some(run.n_cases as u64));
    GateResponse {
        status: status.into(),
        run_id: Some(run.id.clone()),
        mean: run.mean_score,
        baseline,
        n,
        caveat,
        judge_trust,
    }
}

pub(crate) async fn benchmark_gate(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<GateResponse>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let bench = load_benchmark_authorized(&st, &p, &id).await?;
    // Keyed on the benchmark's own (rubric, judge) pair, so a benchmark that switched judges does
    // not inherit the previous one's calibration.
    let trust = judges::lookup(
        &st,
        &bench.project_id,
        bench.rubric_id.as_deref(),
        &bench.judge_model,
    )
    .await?;
    // A project that requires a trusted judge gets a 409 rather than a `pass` beside an `unknown`:
    // the evidence is unqualified, and a green badge from an unverified instrument is the
    // uncalibrated gate at its most convincing.
    let project = judges::load_project(&st, &bench.project_id).await?;
    if let Some(reason) = judges::policy_block(project.as_ref(), &trust) {
        return Err(ApiError::conflict(reason));
    }
    let store = st.store.clone();
    let sc = p.scope_owned();
    let runs = spawn_db(move || store.list_benchmark_runs(sc.as_deref().into(), &id)).await?;
    Ok(Json(decide_gate(&runs, &bench, Some(trust))))
}

#[cfg(test)]
mod tests {
    use super::{embed_recurrence, embed_reserved, reject_reserved_target_keys};
    use crate::benchmarks_target::validate_target_matrix;

    /// The judge-trust annotation is exercised through the handler and `judges::policy_block`;
    /// these cases are about the *evidence* verdict, so they pass none.
    fn decide_gate(runs: &[BenchmarkRun], bench: &Benchmark) -> super::GateResponse {
        super::decide_gate(runs, bench, None)
    }
    use lighttrack_core::{Benchmark, BenchmarkRun};
    use serde_json::json;

    /// A benchmark carrying just the baseline, built via serde like `run` below.
    fn bench(baseline: Option<f64>) -> Benchmark {
        serde_json::from_value(json!({
            "name": "b", "rubric": "r", "judge_model": "haiku", "baseline_score": baseline,
        }))
        .unwrap()
    }

    /// Build a run via serde so the test doesn't hand-construct every field.
    fn run(
        status: &str,
        finished: bool,
        mean: Option<f64>,
        report: serde_json::Value,
    ) -> BenchmarkRun {
        let mut v = json!({
            "id": format!("run-{status}"), "benchmark_id": "b", "started_at": "2026-01-01T00:00:00.000000000Z",
            "n_cases": 5, "mean_score": mean, "status": status, "report": report,
        });
        if finished {
            v["finished_at"] = json!("2026-01-01T00:01:00.000000000Z");
        }
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn gate_no_runs_when_none_finished() {
        let g = decide_gate(&[], &bench(Some(0.8)));
        assert_eq!(g.status, "no_runs");
        // A run that never finished is ignored.
        let g = decide_gate(
            &[run("passed", false, Some(0.9), json!(null))],
            &bench(Some(0.8)),
        );
        assert_eq!(g.status, "no_runs");
    }

    #[test]
    fn gate_maps_honest_statuses() {
        let g = decide_gate(
            &[run("passed", true, Some(0.9), json!({ "n": 30 }))],
            &bench(Some(0.8)),
        );
        assert_eq!(g.status, "pass");
        assert_eq!(g.n, Some(30)); // report n wins over n_cases
        assert_eq!(g.run_id.as_deref(), Some("run-passed"));

        assert_eq!(
            decide_gate(
                &[run("regressed", true, Some(0.5), json!(null))],
                &bench(Some(0.8))
            )
            .status,
            "regressed"
        );
        assert_eq!(
            decide_gate(
                &[run("no_baseline", true, Some(0.5), json!(null))],
                &bench(None)
            )
            .status,
            "no_baseline"
        );
    }

    #[test]
    fn gate_never_passes_a_cost_halted_run() {
        // The trap: a halted run whose partial mean happens to clear the baseline. If `partial` fell
        // through to the legacy scalar compare it would come back `pass` on 30% of the dataset.
        let g = decide_gate(
            &[run("partial", true, Some(0.95), json!(null))],
            &bench(Some(0.8)),
        );
        assert_eq!(g.status, "partial");
        let g = decide_gate(
            &[run("aborted", true, Some(0.95), json!(null))],
            &bench(Some(0.8)),
        );
        assert_eq!(g.status, "partial");
    }

    #[test]
    fn gate_legacy_status_falls_back_to_scalar() {
        // "completed" predates honest statuses → scalar mean-vs-baseline compare.
        assert_eq!(
            decide_gate(
                &[run("completed", true, Some(0.5), json!(null))],
                &bench(Some(0.8))
            )
            .status,
            "regressed"
        );
        assert_eq!(
            decide_gate(
                &[run("completed", true, Some(0.9), json!(null))],
                &bench(Some(0.8))
            )
            .status,
            "pass"
        );
        // No baseline → no_baseline; n falls back to n_cases when the report has none.
        let g = decide_gate(
            &[run("completed", true, Some(0.9), json!(null))],
            &bench(None),
        );
        assert_eq!(g.status, "no_baseline");
        assert_eq!(g.n, Some(5));
    }

    #[test]
    fn gate_uses_latest_finished_run() {
        // Store returns newest-first; the first finished run wins.
        let runs = [
            run("regressed", true, Some(0.5), json!(null)),
            run("passed", true, Some(0.9), json!(null)),
        ];
        assert_eq!(decide_gate(&runs, &bench(Some(0.8))).status, "regressed");
    }

    #[test]
    fn gate_refuses_the_floor_when_the_dataset_was_not_frozen() {
        // `stamp_pins` records the dataset's frozen state on every run. An unfrozen dataset means
        // the case set could have moved between the baseline's establishment and this run, so the
        // two means are over different populations and neither `pass` nor `regressed` is a claim
        // anyone can defend. It degrades to the UNVERIFIED lane, not to a verdict.
        let unfrozen = json!({ "dataset_frozen": false, "dataset_version": 7 });

        // The dangerous direction: a run that would have passed. A silent `pass` here is a gate
        // that cannot fire, which is indistinguishable from a gate that is working.
        let g = decide_gate(
            &[run("passed", true, Some(0.9), unfrozen.clone())],
            &bench(Some(0.8)),
        );
        assert_eq!(g.status, "no_baseline");
        let caveat = g.caveat.expect("the refused floor names its condition");
        assert!(caveat.contains("UNFROZEN"), "{caveat}");
        assert!(
            caveat.contains("version 7"),
            "the version is named: {caveat}"
        );

        // And the other direction: a `regressed` verdict resting on the same unusable comparison is
        // not a regression either. Reporting one would be a false alarm with a number behind it.
        let g = decide_gate(
            &[run("regressed", true, Some(0.5), unfrozen.clone())],
            &bench(Some(0.8)),
        );
        assert_eq!(g.status, "no_baseline");
        assert!(g.caveat.is_some());

        // A legacy status reaching the scalar compare gets the predicate too — that path is the one
        // with no significance testing at all, so it needs it most.
        let g = decide_gate(
            &[run("completed", true, Some(0.9), unfrozen)],
            &bench(Some(0.8)),
        );
        assert_eq!(g.status, "no_baseline");
        assert!(g.caveat.is_some());
    }

    #[test]
    fn gate_refuses_the_floor_when_the_judge_moved() {
        // `stamp_pins` freezes the judge (and the rubric) that produced a run's score into that
        // run's report. The benchmark row carries the judge it uses *now*. When the two disagree,
        // the run's mean and the benchmark's baseline came out of different instruments, so
        // subtracting them is arithmetic with no claim behind it — the same defect the
        // unfrozen-dataset predicate already refuses, arriving through the judge instead of
        // through the case set.
        let moved = json!({ "judge_model": "sonnet", "dataset_frozen": true });

        // The dangerous direction first: a run that would have passed.
        let g = decide_gate(
            &[run("passed", true, Some(0.9), moved.clone())],
            &bench(Some(0.8)),
        );
        assert_eq!(g.status, "no_baseline");
        let caveat = g.caveat.expect("the refused floor names its condition");
        assert!(
            caveat.contains("sonnet"),
            "the judge that scored the run is named: {caveat}"
        );
        assert!(
            caveat.contains("haiku"),
            "the judge the benchmark uses now is named: {caveat}"
        );

        // And a `regressed` verdict resting on the same incomparable pair is not a regression.
        let g = decide_gate(
            &[run("regressed", true, Some(0.5), moved)],
            &bench(Some(0.8)),
        );
        assert_eq!(g.status, "no_baseline");
        assert!(g.caveat.is_some());

        // Agreement is the comparable case: the verdict stands and no caveat is invented.
        let g = decide_gate(
            &[run(
                "passed",
                true,
                Some(0.9),
                json!({ "judge_model": "haiku" }),
            )],
            &bench(Some(0.8)),
        );
        assert_eq!(g.status, "pass");
        assert_eq!(g.caveat, None);

        // Absence is not disagreement. A run that predates the pin stamps no judge, and reading
        // that silence as drift would retire every legacy run's verdict at once.
        let g = decide_gate(
            &[run("passed", true, Some(0.9), json!({ "n": 30 }))],
            &bench(Some(0.8)),
        );
        assert_eq!(g.status, "pass");
        assert_eq!(g.caveat, None);
    }

    #[test]
    fn gate_keeps_its_verdict_when_the_dataset_was_frozen_or_absent() {
        // A frozen dataset is the comparable case: the verdict stands, and no caveat is invented.
        let frozen = json!({ "dataset_frozen": true, "dataset_version": 7 });
        let g = decide_gate(
            &[run("passed", true, Some(0.9), frozen.clone())],
            &bench(Some(0.8)),
        );
        assert_eq!(g.status, "pass");
        assert_eq!(g.caveat, None);

        let g = decide_gate(
            &[run("regressed", true, Some(0.5), frozen)],
            &bench(Some(0.8)),
        );
        assert_eq!(g.status, "regressed");
        assert_eq!(g.caveat, None);

        // An inline dataset stamps no frozen flag at all. The predicate reads absence as "nothing
        // says the cases moved" rather than as a refusal — a benchmark carrying its own cases has
        // no separate dataset to drift underneath it.
        let g = decide_gate(
            &[run("passed", true, Some(0.9), json!({ "n": 30 }))],
            &bench(Some(0.8)),
        );
        assert_eq!(g.status, "pass");
        assert_eq!(g.caveat, None);
    }

    #[test]
    fn gate_does_not_relabel_states_that_never_consulted_the_baseline() {
        let unfrozen = json!({ "dataset_frozen": false, "dataset_version": 7 });

        // `partial` is already unverified for a different and more specific reason — the run judged
        // part of its dataset. Overwriting it with `no_baseline` would trade one honest state for
        // another and lose why, so the predicate leaves it alone.
        let g = decide_gate(
            &[run("partial", true, Some(0.95), unfrozen.clone())],
            &bench(Some(0.8)),
        );
        assert_eq!(g.status, "partial");
        assert_eq!(g.caveat, None);

        // With no baseline at all there is no floor to refuse: `no_baseline` from absence is a
        // different state from `no_baseline` from expiry, and only the second carries a caveat.
        let g = decide_gate(&[run("completed", true, Some(0.9), unfrozen)], &bench(None));
        assert_eq!(g.status, "no_baseline");
        assert_eq!(g.caveat, None);
    }

    #[test]
    fn non_array_targets_pass_through() {
        assert!(validate_target_matrix(&json!(null)).is_ok());
        assert!(validate_target_matrix(&json!({ "endpoint": "https://x" })).is_ok());
        assert!(validate_target_matrix(&json!("legacy")).is_ok());
    }

    #[test]
    fn valid_matrix_ok_malformed_rejected() {
        assert!(
            validate_target_matrix(&json!([{ "provider": "openai", "model": "gpt-4o" }])).is_ok()
        );
        // Missing required `provider` → rejected (would otherwise silently degrade to simple mode).
        assert!(validate_target_matrix(&json!([{ "model": "x" }])).is_err());
        assert!(validate_target_matrix(&json!(["nope"])).is_err());
    }

    #[test]
    fn embed_recurrence_into_object_and_null() {
        // Null target becomes a fresh object carrying the interval.
        assert_eq!(
            embed_recurrence(json!(null), 3600).unwrap(),
            json!({ "schedule_interval_secs": 3600 })
        );
        // An existing free-form object keeps its keys and gains the interval.
        assert_eq!(
            embed_recurrence(json!({ "endpoint": "https://x" }), 60).unwrap(),
            json!({ "endpoint": "https://x", "schedule_interval_secs": 60 })
        );
    }

    #[test]
    fn embed_recurrence_rejects_matrix_and_scalars() {
        // A comparison matrix (array) has no room for a sibling key → hard error, not a silent drop.
        assert!(
            embed_recurrence(json!([{ "provider": "openai", "model": "gpt-4o" }]), 60).is_err()
        );
        assert!(embed_recurrence(json!("legacy-string"), 60).is_err());
    }

    /// The reservation is only a reservation where a caller cannot write the name, and the refusal
    /// has to name the field that replaces it — a 400 that says "reserved" and stops leaves the
    /// caller with a capability the documentation told them to reach for.
    #[test]
    fn a_caller_supplied_reserved_key_is_refused_with_the_repair_named() {
        let e = reject_reserved_target_keys(&json!({
            "endpoint": "https://x",
            "regression_dataset": "my-own-note"
        }))
        .expect_err("a reserved key a caller wrote is refused");
        assert!(e.contains("regression_dataset"), "{e}");
        assert!(e.contains("Send the matching request field"), "{e}");

        let both = reject_reserved_target_keys(&json!({
            "schedule_interval_secs": 60,
            "regression_dataset": "d"
        }))
        .expect_err("both reserved keys are refused");
        assert!(both.contains("those keys are"), "{both}");

        // The control, and the whole point of the design: every other name in this object still
        // belongs to the caller. A door that refused unknown keys would have broken the free-form
        // contract instead of reserving anything.
        reject_reserved_target_keys(&json!({
            "endpoint": "https://x",
            "regression_notes": "mine",
            "schedule": { "interval": 60 }
        }))
        .expect("an unreserved name is the caller's");
        // Shapes that cannot carry a sibling key have nothing to refuse.
        reject_reserved_target_keys(&json!([{ "provider": "openai", "model": "gpt-4o" }]))
            .expect("a matrix target");
        reject_reserved_target_keys(&json!(null)).expect("an absent target");
    }

    #[test]
    fn the_host_writes_the_reserved_key_the_caller_may_not() {
        assert_eq!(
            embed_reserved(
                json!({ "endpoint": "https://x" }),
                "regression_dataset",
                json!("support-failures")
            )
            .unwrap(),
            json!({ "endpoint": "https://x", "regression_dataset": "support-failures" })
        );
        assert!(embed_reserved(
            json!([{ "provider": "openai" }]),
            "regression_dataset",
            json!("d")
        )
        .is_err());
    }
}
