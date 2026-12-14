//! Benchmark definitions, their run history, the CI gate verdict, and the two doors that
//! produce a run.

use crate::dsl::*;
use crate::types::*;
use Access::*;
use KeyScope::*;

pub(crate) const ENDPOINTS: &[Endpoint] = &[
    Endpoint {
        id: "create_benchmark",
        method: Method::Post,
        path: "/v1/projects/{id}/benchmarks",
        access: Admin,
        mutating: true,
        ground_truth: true,
        params: &[
            pm("id", "project", "project id"),
            br("name", JsonTy::String, "benchmark name"),
            b("rubric", JsonTy::String, "freeform rubric text (single-score mode)"),
            b("rubric_id", JsonTy::String, "structured rubric id (per-dimension mode)"),
            b("judge_model", JsonTy::String, "[provider/]model (default opus@xhigh)"),
            b(
                "use_case",
                JsonTy::String,
                "key of the declared use case this benchmark certifies; an unknown key is a 400 \
                 naming the declared keys, absent stays allowed",
            ),
            // The first row to carry a removal marker. `target` and `targets` have been two ways
            // to say the same thing since the comparison matrix landed; a self-hosted caller that
            // still sends `target` now learns the version that stops accepting it from
            // /openapi.json and /v1/capabilities, not from a release note.
            Param {
                deprecated: Some(Deprecation {
                    stage: DeprecationStage::Advertised,
                    removed_in: "0.2.0",
                    replacement: "send a one-element `targets` array instead",
                }),
                ..b("target", JsonTy::Object, "single generation target; superseded by `targets`")
            },
            Param {
                name: "targets",
                kind: ParamKind::Body,
                ty: JsonTy::Array,
                doc: "comparison matrix: one candidate per target",
                schema: Some(crate::nested::BENCHMARK_TARGETS),
                ..Param::DEFAULT
            },
            Param {
                name: "dataset",
                kind: ParamKind::Body,
                ty: JsonTy::Array,
                doc: "inline cases; a case's optional `difficulty` is easy|medium|hard, and any \
                      other spelling refuses the whole request rather than storing that case \
                      ungraded",
                schema: Some(crate::nested::BENCHMARK_DATASET),
                ..Param::DEFAULT
            },
            b("dataset_ref", JsonTy::String, "stored dataset id, instead of (or beside) `dataset`"),
            b(
                "baseline_score",
                JsonTy::Number,
                "the mean a run must not fall below (0.0..=1.0 — run means are normalized, so \
                 this is a fraction and not a percentage; 85 is rejected, 0.85 is meant)",
            ),
            b(
                "schedule_interval_secs",
                JsonTy::Integer,
                "opt-in recurrence; rejected for a comparison-matrix target",
            ),
            b(
                "regression_dataset",
                JsonTy::String,
                "opt-in failure mining: the dataset NAME each failing verdict appends to. The \
                 service writes it into the reserved `target.regression_dataset` key; a caller \
                 that sends that key inside `target` itself is refused, because the key is read \
                 as policy and `target` is otherwise the caller's to fill",
            ),
        ],
        response: TypeRef::Named("Benchmark"),
        mcp: Some(McpTool {
            name: "create_benchmark",
            description: "Create a benchmark definition. Use `rubric` (freeform text) or `rubric_id` (structured). Supply an inline `dataset` or a `dataset_ref`; `targets` defines a multi-model comparison matrix.",
            read_only: false,
            args: &[
                "id", "name", "rubric", "rubric_id", "judge_model", "dataset_ref", "dataset",
                "targets", "baseline_score", "use_case",
            ],
            ..McpTool::DEFAULT
        }),
        doc: "Define a benchmark: a dataset, a rubric, a judge, and optionally a target matrix.",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "list_benchmarks",
        method: Method::Get,
        path: "/v1/projects/{id}/benchmarks",
        access: Key(Read),
        params: &[pm("id", "project", "project id")],
        response: TypeRef::ArrayOf("Benchmark"),
        mcp: Some(McpTool {
            name: "list_benchmarks",
            description: "List a project's benchmark definitions (with inline datasets).",
            args: &["id"],
            ..McpTool::DEFAULT
        }),
        render_kind: Some("list_benchmarks"),
        doc: "A project's benchmark definitions.",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "get_benchmark",
        method: Method::Get,
        path: "/v1/benchmarks/{id}",
        access: Key(Read),
        params: &[pm("id", "benchmark", "benchmark id")],
        response: TypeRef::Named("Benchmark"),
        mcp: Some(McpTool {
            name: "get_benchmark",
            description: "Fetch one benchmark definition by id.",
            args: &["id"],
            ..McpTool::DEFAULT
        }),
        render_kind: Some("get_benchmark"),
        doc: "One benchmark by id, scoped to the caller's project.",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "list_benchmark_runs",
        method: Method::Get,
        path: "/v1/benchmarks/{id}/runs",
        access: Key(Read),
        params: &[pm("id", "benchmark", "benchmark id")],
        response: TypeRef::ArrayOf("BenchmarkRun"),
        mcp: Some(McpTool {
            name: "get_benchmark_runs",
            description: "Run history (scorecards: mean score, pass rate, cost, status) for a benchmark.",
            args: &["id"],
            ..McpTool::DEFAULT
        }),
        render_kind: Some("get_benchmark_runs"),
        doc: "A benchmark's run history, newest first.",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "benchmark_gate",
        method: Method::Get,
        path: "/v1/benchmarks/{id}/gate",
        access: Key(Read),
        params: &[pm("id", "benchmark", "benchmark id")],
        response: TypeRef::Untyped(
            "{ status: pass|regressed|no_baseline|no_runs|partial, run_id?, mean?, baseline?, n?, \
             judge_trust? } — the verdict from the latest FINISHED run, plus whether the judge \
             behind it has ever been checked against a human.",
        ),
        mcp: Some(McpTool {
            name: "check_benchmark_gate",
            description: "CI-gate verdict for a benchmark from its latest finished run: pass | regressed | no_baseline | no_runs, with the supporting run id, mean, baseline, and case count. Use in a pipeline step to block a regression.",
            args: &["id"],
            ..McpTool::DEFAULT
        }),
        render_kind: Some("check_benchmark_gate"),
        doc: "CI-gate verdict from the latest finished run; 409 when policy requires a trusted judge.",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "benchmark_corrected",
        method: Method::Get,
        path: "/v1/benchmarks/{id}/corrected",
        access: Key(Read),
        params: &[
            pm("id", "benchmark", "benchmark id"),
            q("matrix", "a matrix id, or `latest` (the default) for the newest comparison"),
            q(
                "baseline",
                "a target of the comparison; adds a paired test on the cases labelled for both",
            ),
        ],
        response: TypeRef::Untyped(
            "{ benchmark_id, matrix_id, threshold, min_labels, confidence, targets: [{ target, \
             run_id, n_cells, n_labels, judged_rate, corrected_rate?, lo?, hi?, status: \
             ok|insufficient_labels|stratum_unlabelled, more_labels_for?: { half_width, labels } \
             }], baseline?: { target, paired: [{ target, source: label, n, status: \
             ok|insufficient_pairs, judged_delta, mean_delta?, z?, p? }] }, labels_truncated? }. Computed on read from the labels the \
             project holds now; nothing is stored and no gate reads it.",
        ),
        mcp: Some(McpTool {
            name: "get_benchmark_corrected",
            description: "Each target's pass rate in a comparison, restated as what a person would have scored it: the judged rate, the human labels used, the corrected rate with a 95% interval, and a status. `insufficient_labels` (under 10 labels on a target) and `stratum_unlabelled` (no label on one side of the judge's verdict) report the judged rate and give no corrected number. `baseline` adds a paired test on the cases a person labelled for both targets. Read-only and computed from the labels present now; it changes no gate verdict.",
            args: &["id", "matrix", "baseline"],
            ..McpTool::DEFAULT
        }),
        cli: Some(&["benchmarks", "corrected"]),
        render_kind: Some("get_benchmark_corrected"),
        doc: "Each target's pass rate restated from human labels, with an interval; computed on read.",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "post_benchmark_run",
        method: Method::Post,
        // The runner's own report-back door: `lt-runner` posts a finished scorecard here and
        // nothing else does. An agent asks the gate; it never writes the evidence the gate reads.
        machine: true,
        path: "/v1/benchmark-runs",
        access: Key(Manage),
        mutating: true,
        ground_truth: true,
        body: Some(TypeRef::Named("BenchmarkRun")),
        response: TypeRef::Named("BenchmarkRun"),
        doc: "Record a finished benchmark run's scorecard; fires the run-completion alert.",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "enqueue_benchmark",
        method: Method::Post,
        path: "/v1/benchmarks/{id}/enqueue",
        // `Key(Operate)`, not `Admin`: starting a stored benchmark is the one write an agent needs,
        // and requiring the admin key for it handed every agent that could run an eval the power to
        // rewrite labels, baselines and rubrics too. NOT a ground-truth row — it starts a
        // measurement; the worker that records the result holds its own key.
        access: Key(Operate),
        mutating: true,
        params: &[
            pm("id", "benchmark", "benchmark id"),
            b("samples", JsonTy::Integer, "runs per case (default 1)"),
            b("heal", JsonTy::Boolean, "attempt prompt healing on low scores (default false)"),
            b("max_cost_usd", JsonTy::Number, "spend ceiling for this run in US dollars; required when the caller is a project (operate) key, and never raises the worker's own --max-cost"),
            // Track residue (M32).
            b("cases", JsonTy::Array, "targeted re-run: only these 1-based case indexes. The run is recorded `partial` (`partial_reason: \"cases\"`) and is never a gate verdict or a baseline; an empty list, a zero or a non-integer is a 400"),
        ],
        response: TypeRef::Named("Job"),
        mcp: Some(McpTool {
            name: "enqueue_benchmark",
            description: "Queue a benchmark run (non-blocking; `lt-runner serve` executes it). Returns the job — poll it with get_job. With an operate key, `max_cost_usd` is required. `cases` (1-based indexes) makes it a targeted re-run of just those cases: cheap, recorded `partial`, and never a gate verdict or a baseline — the gate keeps reading the last whole run.",
            read_only: false,
            args: &["id", "samples", "heal", "max_cost_usd", "cases"],
            ..McpTool::DEFAULT
        }),
        doc: "Queue a `bench_run` job for this benchmark; a runner executes it out of band. An operate key may call it and must state `max_cost_usd`.",
        ..Endpoint::DEFAULT
    },
    // Track residue (M32): appended as one block.
    Endpoint {
        id: "get_benchmark_case_stats",
        method: Method::Get,
        path: "/v1/benchmarks/{id}/case-stats",
        access: Key(Read),
        params: &[
            pm("id", "benchmark", "benchmark id"),
            qt("runs", JsonTy::Integer, "fold the newest N comparable runs of each target (default 5, max 50)"),
            q("label_source", "which labels may raise judge_check: human, or outcome:<policy>[@v<n>]; omit for any"),
            qt("threshold", JsonTy::Number, "pass bar for a label that carries no explicit pass/fail (default 0.7)"),
        ],
        response: TypeRef::Named("BenchmarkCaseStats"),
        mcp: Some(McpTool {
            name: "get_benchmark_case_stats",
            description: "Which cases of a benchmark still tell its targets apart (M32). Folds the newest comparable runs into one row per case: pass counts per target and a class — `separating` (some cell passed and some failed), `hard` (no target passed), `saturated` (every target passed in every run) — plus `judge_check` when a label on the same subject contradicts the judge's verdict. A saturated case measures nothing and is a candidate to retire; a `judge_check` case is kept whatever its class, because it is evidence about the judge. `excluded` counts the runs left out and why.",
            args: &["id", "runs", "label_source", "threshold"],
            ..McpTool::DEFAULT
        }),
        cli: Some(&["benchmarks", "case-stats"]),
        render_kind: Some("get_benchmark_case_stats"),
        doc: "Per-case pass record over the newest comparable runs, classed separating | hard | saturated, with judge_check where a label contradicts the judge.",
        ..Endpoint::DEFAULT
    },
];
