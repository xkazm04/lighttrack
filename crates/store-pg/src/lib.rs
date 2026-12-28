//! Postgres backend for LightTrack — implements the [`lighttrack_store::Store`] trait via `sqlx`,
//! so the same app runs on any managed Postgres (RDS / Cloud SQL / Azure DB / Neon / Supabase).
//!
//! The `Store` trait is synchronous (the SQLite backend is blocking); `sqlx` is async, so `PgStore`
//! owns a small Tokio runtime and `block_on`s each query. Callers already invoke store methods from
//! `spawn_blocking`, so this never blocks the API's async workers.
//!
//! Implements the full `Store` trait, verified against Postgres. This file is wiring: `connect` +
//! the `impl Store` that delegates each method to an `async fn` in a per-domain module (`events`,
//! `scores`, `projects`, `prices`, `benchmarks`, `datasets`, `rubrics`, `jobs`, `revenue`,
//! `relay`, `traces`), mirroring the SQLite backend's layout. `claim_job` and the relay `lease` use
//! `FOR UPDATE SKIP LOCKED … RETURNING` for concurrency-safe atomic dequeues.
//!
//! **Two consume shapes, and one question picks between them: does every effect of this
//! operation land in this database?** Where it does — admission, delivery marking, price
//! fills, the collective replace — one transaction takes the row, does the work and commits,
//! so a crash rolls back the effect *and* the claim together and leaves nothing to reclaim.
//! Those paths carry no claim column, no lease, no fence and no reaper, and they are correct
//! without them; the row lock is the claim and the connection's death is the release. Where
//! it does not — `jobs` runs a benchmark against external judges, `relay` hands an action to
//! a device — the effect outlives any transaction we can hold, so those paths pay the full
//! apparatus: a persisted claim, a `claimed_at` / `lease_fence` the holder renews, and a
//! completion write conditioned on still holding it.
//!
//! The split is currently exact and **nothing enforces it**. Adding one external effect to a
//! local path moves it across the line silently: the transaction stops covering the effect,
//! and the path has none of the machinery that case needs. A function here that grows a
//! network call, an email or a file write changes posture first.

mod admission;
mod alert_channels;
mod alerts;
mod benchmark_matrices;
mod benchmarks;
mod calibrations;
mod collective;
mod contributions;
mod dataset_lineage;
mod datasets;
mod devices;
mod events;
mod jobs;
mod judge_forge;
mod label_sessions;
mod labels;
mod margin_policies;
mod price_fill;
mod prices;
mod projects;
mod prompts;
mod redaction;
mod relay;
mod relay_lease;
mod revenue;
mod rollup;
mod rubrics;
mod schedules;
mod score_summary;
mod scores;
mod tool_calls;
mod traces;
mod unscored;
mod use_case_evidence;
mod use_cases;
mod util;
// Track residue (M32): appended as one block.
mod outcome_policies;
mod outcomes;
// Failure modes (M34): appended as one block.
mod failure_taxonomies;
mod trace_annotations;
mod trace_screens;

use lighttrack_core::time::Timestamp;
use serde_json::Value;
use sqlx::postgres::{PgPool, PgPoolOptions};
use tokio::runtime::Runtime;

use lighttrack_core::{
    Alert, AlertChannel, ApiKey, Benchmark, BenchmarkMatrix, BenchmarkRun, CalibrationRecord,
    CollectiveEntry, ContributionRecord, CostByDimension, Dataset, DatasetItem, Delivery, Device,
    DeviceEligibility, Dimension, Job, JobCancel, JobFinish, JobProgress, Label, LabelFilter,
    LeaseHeld, LimitRule, LimitScope, LlmEvent, ModelPriceRow, Project, Prompt, PromptVersion,
    RelayCancel, RelayOutcome, RelaySettle, RelayTask, RevenueEvent, RollupQuery, RollupRow,
    Rubric, Schedule, Score, TraceSummary, UseCase,
};
use lighttrack_store::{
    capabilities::{Capabilities, Surface},
    Admission, AlertAdmission, AlertFilter, CollectiveFilter, CostRow, EventFilter, EventPage,
    RedactionPostureRow, ReplaceAck, RepriceReport, Result, ScopeUsage, ScoreFilter,
    ScoreSummaryRow, Store, StoreError, TraceEvents, TraceFilter, TracePage, Usage, UseCaseCostRow,
    UseCaseEvidenceRow,
};

use lighttrack_store::Scope;
use util::pgerr;

const SCHEMA: &str = include_str!("../../../schema/postgres/001_init.sql");

/// Postgres-backed [`Store`].
pub struct PgStore {
    pool: PgPool,
    rt: Runtime,
}

impl PgStore {
    /// Connect (sslmode=prefer by default: TLS for cloud, plaintext fallback for local Docker) and
    /// ensure the schema exists.
    pub fn connect(database_url: &str) -> Result<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(|e| StoreError::Other(format!("tokio runtime: {e}")))?;
        let pool = rt
            .block_on(async {
                PgPoolOptions::new()
                    .max_connections(5)
                    .connect(database_url)
                    .await
            })
            .map_err(pgerr)?;
        let store = Self { pool, rt };
        store.init_schema()?;
        Ok(store)
    }
}

impl PgStore {
    /// What this backend implements today, read off the `impl Store` block below.
    ///
    /// `Rollup` is the primitive the forecast and margin surfaces read through: implementing it
    /// once is what makes `Forecast` and `MarginBreakdowns` answer here (their methods default over
    /// it), instead of the 501s `/v1/forecast` and three `/v1/margin/*` routes used to return.
    ///
    /// The absent surfaces are honest gaps, not oversights: `Maintenance`/`Metrics` are SQLite-file
    /// concerns a managed Postgres owns itself. Each refuses with `Unsupported` (HTTP 501) and the
    /// conformance suite asserts that refusal.
    pub const SURFACES: &'static [Surface] = &[
        Surface::EventsCore,
        Surface::EventFilters,
        Surface::Rollup,
        Surface::Forecast,
        Surface::MarginBreakdowns,
        Surface::RedactionPosture,
        Surface::RevenueReprice,
        Surface::ScoreFilters,
        Surface::Traces,
        Surface::ProjectAdmin,
        Surface::KeyAdmin,
        Surface::LimitLifecycle,
        Surface::MarginPolicies,
        Surface::JobLeases,
        Surface::Relay,
        Surface::Devices,
        // The hub runs here: a managed Postgres is where a public leaderboard is actually deployed,
        // so a 501 on `/v1/collective/*` was the gap that mattered most.
        Surface::Collective,
        Surface::Schedules,
        // The prompt registry, and with it the promotion gate. It used to 501 here, which meant the
        // one place a prompt edit becomes a measurable quality step did not exist on the managed
        // deployments the product actually runs on.
        Surface::Prompts,
        Surface::Pricing,
        // The ledger and its routing table: this is the backend that actually runs
        // multi-replica, which is the deployment an in-memory cooldown map could never
        // deduplicate across.
        Surface::Alerts,
        Surface::AlertRouting,
        // The contributor-side ledger. It ships with the hub for a reason: the hash gate that keeps
        // a scheduled push from tripping a hub'''s own min_interval IS a read of this table, so a
        // backend that answered it empty would push on every single interval.
        Surface::Contributions,
        // The served-version quality ledger (M23). The registry and the promotion gate already run
        // here; without this the loop stops at promotion on the one deployment that has production
        // traffic to measure.
        Surface::ScoreSummaries,
        // The human verdict ledger and its calibration history. Declared here because this is the
        // backend a real deployment gates promotions on: a 501 (or worse, an empty label listing)
        // would leave `require_trusted_judge` unenforceable exactly where it matters.
        Surface::Labels,
        Surface::Calibrations,
        // Versioned eval corpora (M24). Declared here because this is the backend a deployment with
        // enough traffic to *need* a stratified or failure-mined corpus actually runs on: refusing
        // it would leave the loop that turns production failures into permanent eval cases existing
        // only on the laptop backend, and `Dataset::version` pinned at 1 wherever it matters.
        Surface::DatasetLineage,
        // The declared inventory of call sites. Served here because this is the backend carrying
        // production traffic: a 501 on the registry would mean the declared-vs-observed report
        // exists only on the laptop backend.
        Surface::UseCases,
        // Label sessions. Served here because this is the multi-replica backend: ending a session
        // is the moment its calibration is written, and only a database-side compare-and-set
        // keeps two replicas from each writing one.
        Surface::LabelSessions,
        // Judge forge, for the same reason: a sealed half is opened by one database-side
        // compare-and-set, which is what makes "once" true across replicas.
        Surface::JudgeForge,
        // Observed MCP tool calls (mcp-forge). Served here because this is where a deployed MCP
        // server's telemetry lands; a refusal would leave the connector laptop-only.
        Surface::ToolCalls,
        // Track residue (M32): the outcome ledger. Served here because this is the backend with
        // real users behind the answers, which is the only place an outcome comes from.
        Surface::Outcomes,
        // Failure modes (M34). Served here because deployed traffic is where a failure mode is
        // found, and the version race is only settled by a database-side unique key.
        Surface::FailureModes,
    ];

    /// This backend's manifest as a pure function of the type — `lighttrack-store`'s parity-doc
    /// test renders the matrix from it without a live database.
    pub fn manifest() -> Capabilities {
        // Check-and-insert is one transaction, serialized per project by a transaction-scoped
        // advisory lock — across every API process sharing the database. See `admission`.
        Capabilities::new("postgres", Self::SURFACES, true)
    }
}

impl Store for PgStore {
    fn capabilities(&self) -> Capabilities {
        Self::manifest()
    }

    fn init_schema(&self) -> Result<()> {
        self.rt
            .block_on(async { sqlx::raw_sql(SCHEMA).execute(&self.pool).await })
            .map_err(pgerr)?;
        Ok(())
    }

    // --- events ---
    fn insert_event(&self, ev: &LlmEvent) -> Result<()> {
        self.rt.block_on(events::insert(&self.pool, ev))
    }
    fn insert_event_checked(&self, ev: &LlmEvent) -> Result<Admission> {
        self.rt
            .block_on(admission::insert_event_checked(&self.pool, ev))
    }
    fn insert_events_checked(&self, evs: &[LlmEvent]) -> Vec<Result<Admission>> {
        self.rt
            .block_on(admission::insert_events_checked(&self.pool, evs))
    }
    fn list_events(&self, project: Scope<'_>, limit: usize) -> Result<Vec<LlmEvent>> {
        let project = project.project();
        self.rt.block_on(events::list(&self.pool, project, limit))
    }
    fn list_events_filtered(
        &self,
        project: Scope<'_>,
        filter: &EventFilter,
        limit: usize,
    ) -> Result<EventPage> {
        let project = project.project();
        self.rt
            .block_on(events::list_filtered(&self.pool, project, filter, limit))
    }
    fn cost_summary(&self, project: Scope<'_>) -> Result<Vec<CostRow>> {
        let project = project.project();
        self.rt.block_on(events::cost_summary(&self.pool, project))
    }
    /// The grouped-rollup primitive. Everything in the forecast and margin-breakdown surfaces
    /// reaches Postgres through the trait defaults over this one method.
    fn rollup(&self, q: &RollupQuery<'_>) -> Result<Vec<RollupRow>> {
        self.rt.block_on(rollup::rollup(&self.pool, q))
    }
    fn cost_summary_windowed(
        &self,
        project: Scope<'_>,
        since: Option<Timestamp>,
        until: Option<Timestamp>,
    ) -> Result<Vec<CostRow>> {
        let project = project.project();
        self.rt.block_on(events::cost_summary_windowed(
            &self.pool, project, since, until,
        ))
    }
    fn usecase_costs(
        &self,
        project: Scope<'_>,
        since: Option<Timestamp>,
    ) -> Result<Vec<UseCaseCostRow>> {
        let project = project.project();
        self.rt
            .block_on(events::usecase_costs(&self.pool, project, since))
    }
    fn usage_since(&self, project: &str, since: Timestamp) -> Result<Usage> {
        self.rt
            .block_on(events::usage_since(&self.pool, project, since))
    }
    fn usage_since_scoped(
        &self,
        project: &str,
        since: Timestamp,
        scope: &LimitScope,
    ) -> Result<Usage> {
        // A `Model` scope's membership is the canonical family, wider than `= $3`. One authority
        // for the fold (`lighttrack_store::scope_usage`), so this backend's ledger and the gate
        // cannot disagree about what is inside the scope. Exact-value dimensions keep their
        // indexed equality query.
        if scope.folds_canonical_family() {
            return lighttrack_store::scope_usage::usage_for_scope(
                |q| self.rollup(q),
                project,
                since,
                None,
                scope,
            );
        }
        self.rt.block_on(events::usage_since_scoped(
            &self.pool, project, since, scope,
        ))
    }
    fn usage_by_scope(
        &self,
        project: &str,
        since: Timestamp,
        kind: &str,
    ) -> Result<Vec<ScopeUsage>> {
        self.rt
            .block_on(events::usage_by_scope(&self.pool, project, since, kind))
    }
    fn redaction_posture(
        &self,
        project: Scope<'_>,
        since: Timestamp,
    ) -> Result<Vec<RedactionPostureRow>> {
        let project = project.project();
        self.rt
            .block_on(redaction::posture(&self.pool, project, since))
    }
    fn get_event(&self, scope: Scope<'_>, id: &str) -> Result<Option<LlmEvent>> {
        self.rt
            .block_on(events::get(&self.pool, scope.project(), id))
    }

    // --- traces ---
    // Implemented, not inherited: the trait defaults refuse with `Unsupported` (HTTP 501), which on
    // the backend most deployments actually run meant the whole trace surface was missing. Semantics
    // are ported from the SQLite reference — see `traces`.
    fn list_traces(&self, project: Scope<'_>, limit: usize) -> Result<Vec<TraceSummary>> {
        let project = project.project();
        self.rt
            .block_on(traces::list_summaries(&self.pool, project, limit))
    }
    fn list_traces_filtered(
        &self,
        project: Scope<'_>,
        filter: &TraceFilter,
        limit: usize,
    ) -> Result<TracePage> {
        let project = project.project();
        self.rt.block_on(traces::list_summaries_filtered(
            &self.pool, project, filter, limit,
        ))
    }
    fn list_trace_events(
        &self,
        project: Scope<'_>,
        trace_id: &str,
        max_spans: usize,
    ) -> Result<TraceEvents> {
        let project = project.project();
        self.rt.block_on(traces::list_by_trace(
            &self.pool, project, trace_id, max_spans,
        ))
    }
    fn list_trace_scores(&self, project: Scope<'_>, trace_id: &str) -> Result<Vec<Score>> {
        let project = project.project();
        self.rt
            .block_on(traces::list_scores_by_trace(&self.pool, project, trace_id))
    }

    // --- projects / api keys / limits ---
    fn create_project(&self, p: &Project) -> Result<()> {
        self.rt.block_on(projects::create(&self.pool, p))
    }
    fn update_project(&self, p: &Project) -> Result<bool> {
        self.rt.block_on(projects::update(&self.pool, p))
    }
    fn get_project(&self, id: &str) -> Result<Option<Project>> {
        self.rt.block_on(projects::get(&self.pool, id))
    }
    fn list_projects(&self) -> Result<Vec<Project>> {
        self.rt.block_on(projects::list(&self.pool))
    }
    fn create_api_key(&self, k: &ApiKey) -> Result<()> {
        self.rt.block_on(projects::create_key(&self.pool, k))
    }
    fn find_api_key_by_prefix(&self, prefix: &str) -> Result<Option<ApiKey>> {
        self.rt
            .block_on(projects::find_key_by_prefix(&self.pool, prefix))
    }
    fn touch_api_key(&self, id: &str, when: Timestamp) -> Result<()> {
        self.rt.block_on(projects::touch_key(&self.pool, id, when))
    }
    fn list_api_keys(&self, project: &str) -> Result<Vec<ApiKey>> {
        self.rt.block_on(projects::list_keys(&self.pool, project))
    }
    fn set_api_key_revoked(&self, id: &str, revoked: bool) -> Result<bool> {
        self.rt
            .block_on(projects::set_key_revoked(&self.pool, id, revoked))
    }
    fn set_api_key_expiry(&self, id: &str, when: Option<Timestamp>) -> Result<bool> {
        self.rt
            .block_on(projects::set_key_expiry(&self.pool, id, when))
    }
    fn create_limit_rule(&self, r: &LimitRule) -> Result<()> {
        self.rt.block_on(projects::create_limit(&self.pool, r))
    }
    fn list_limit_rules(&self, project: &str, only_enabled: bool) -> Result<Vec<LimitRule>> {
        self.rt
            .block_on(projects::list_limits(&self.pool, project, only_enabled))
    }
    fn get_limit_rule(&self, scope: Scope<'_>, id: &str) -> Result<Option<LimitRule>> {
        self.rt
            .block_on(projects::get_limit(&self.pool, scope.project(), id))
    }
    fn update_limit_rule(&self, scope: Scope<'_>, r: &LimitRule) -> Result<bool> {
        self.rt
            .block_on(projects::update_limit(&self.pool, scope.project(), r))
    }
    fn delete_limit_rule(&self, scope: Scope<'_>, id: &str) -> Result<bool> {
        self.rt
            .block_on(projects::delete_limit(&self.pool, scope.project(), id))
    }

    // --- margin policies ---
    fn create_margin_policy(&self, p: &lighttrack_core::MarginPolicy) -> Result<()> {
        self.rt.block_on(margin_policies::create(&self.pool, p))
    }
    fn list_margin_policies(
        &self,
        project: &str,
        only_enabled: bool,
    ) -> Result<Vec<lighttrack_core::MarginPolicy>> {
        self.rt
            .block_on(margin_policies::list(&self.pool, project, only_enabled))
    }
    fn get_margin_policy(
        &self,
        scope: Scope<'_>,
        id: &str,
    ) -> Result<Option<lighttrack_core::MarginPolicy>> {
        self.rt
            .block_on(margin_policies::get(&self.pool, scope.project(), id))
    }
    fn delete_margin_policy(&self, scope: Scope<'_>, id: &str) -> Result<bool> {
        self.rt
            .block_on(margin_policies::delete(&self.pool, scope.project(), id))
    }

    // --- scores ---
    fn insert_score(&self, s: &Score) -> Result<()> {
        self.rt.block_on(scores::insert(&self.pool, s))
    }
    fn get_score(&self, scope: Scope<'_>, id: &str) -> Result<Option<Score>> {
        self.rt
            .block_on(scores::get(&self.pool, scope.project(), id))
    }
    fn list_scores(&self, project: Scope<'_>, limit: usize) -> Result<Vec<Score>> {
        let project = project.project();
        self.rt.block_on(scores::list(&self.pool, project, limit))
    }
    fn list_scores_filtered(
        &self,
        project: Scope<'_>,
        filter: &ScoreFilter,
        limit: usize,
    ) -> Result<Vec<Score>> {
        let project = project.project();
        self.rt
            .block_on(scores::list_filtered(&self.pool, project, filter, limit))
    }
    fn list_run_scores(
        &self,
        run_id: &str,
        project: Scope<'_>,
        limit: usize,
    ) -> Result<Vec<Score>> {
        let project = project.project();
        self.rt
            .block_on(scores::list_by_run(&self.pool, run_id, project, limit))
    }
    fn list_unscored_events(
        &self,
        project: Scope<'_>,
        prompt: Option<&str>,
        limit: usize,
    ) -> Result<Vec<LlmEvent>> {
        self.rt.block_on(unscored::list_unscored(
            &self.pool,
            project.project(),
            prompt,
            limit,
        ))
    }
    fn scored_event_ids(&self, scope: Scope<'_>, event_ids: &[String]) -> Result<Vec<String>> {
        self.rt.block_on(scores::scored_event_ids(
            &self.pool,
            scope.project(),
            event_ids,
        ))
    }
    /// Verdicts grouped by a value on the joined event row (M23) — the served-version quality
    /// ledger. This is the backend production runs on, so a quality surface that only answered on
    /// SQLite would be a surface that does not exist.
    fn score_summary_by_dimension(
        &self,
        project: Scope<'_>,
        dim: Dimension,
        since: Timestamp,
        until: Option<Timestamp>,
        rubric_id: Option<&str>,
    ) -> Result<Vec<ScoreSummaryRow>> {
        let project = project.project();
        self.rt.block_on(score_summary::score_summary(
            &self.pool, project, dim, since, until, rubric_id,
        ))
    }

    // --- prices ---
    fn upsert_price(&self, p: &ModelPriceRow) -> Result<()> {
        self.rt.block_on(prices::upsert(&self.pool, p))
    }
    fn seed_prices(&self, rows: &[ModelPriceRow]) -> Result<()> {
        self.rt.block_on(prices::seed(&self.pool, rows))
    }
    fn list_prices(&self) -> Result<Vec<ModelPriceRow>> {
        self.rt.block_on(prices::list(&self.pool))
    }
    fn list_price_history(&self, provider: &str, model: &str) -> Result<Vec<ModelPriceRow>> {
        self.rt
            .block_on(prices::history(&self.pool, provider, model))
    }
    fn fill_unpriced_cost(&self, f: &lighttrack_store::pricing::PriceFill<'_>) -> Result<u64> {
        self.rt.block_on(price_fill::fill(&self.pool, f))
    }

    // --- benchmarks ---
    fn create_benchmark(&self, b: &Benchmark) -> Result<()> {
        self.rt.block_on(benchmarks::create(&self.pool, b))
    }
    fn get_benchmark(&self, scope: Scope<'_>, id: &str) -> Result<Option<Benchmark>> {
        self.rt
            .block_on(benchmarks::get(&self.pool, scope.project(), id))
    }
    fn list_benchmarks(&self, project: &str) -> Result<Vec<Benchmark>> {
        self.rt.block_on(benchmarks::list(&self.pool, project))
    }
    fn create_benchmark_run(&self, r: &BenchmarkRun) -> Result<()> {
        self.rt.block_on(benchmarks::create_run(&self.pool, r))
    }
    fn list_benchmark_runs(
        &self,
        scope: Scope<'_>,
        benchmark_id: &str,
    ) -> Result<Vec<BenchmarkRun>> {
        self.rt.block_on(benchmarks::list_runs(
            &self.pool,
            scope.project(),
            benchmark_id,
        ))
    }

    // --- datasets ---
    fn create_dataset(&self, d: &Dataset) -> Result<()> {
        self.rt.block_on(datasets::create(&self.pool, d))
    }
    fn get_dataset(&self, scope: Scope<'_>, id: &str) -> Result<Option<Dataset>> {
        self.rt
            .block_on(datasets::get(&self.pool, scope.project(), id))
    }
    fn list_datasets(&self, project: Scope<'_>) -> Result<Vec<Dataset>> {
        self.rt
            .block_on(datasets::list(&self.pool, project.project()))
    }
    fn set_dataset_frozen(&self, scope: Scope<'_>, id: &str, frozen: bool) -> Result<()> {
        self.rt.block_on(datasets::set_frozen(
            &self.pool,
            scope.project(),
            id,
            frozen,
        ))
    }
    fn create_dataset_item(&self, item: &DatasetItem) -> Result<()> {
        self.rt.block_on(datasets::create_item(&self.pool, item))
    }
    fn list_dataset_items(&self, scope: Scope<'_>, dataset_id: &str) -> Result<Vec<DatasetItem>> {
        self.rt.block_on(datasets::list_items(
            &self.pool,
            scope.project(),
            dataset_id,
        ))
    }

    // --- rubrics ---
    fn create_rubric(&self, r: &Rubric) -> Result<()> {
        self.rt.block_on(rubrics::create(&self.pool, r))
    }
    fn get_rubric(&self, scope: Scope<'_>, id: &str) -> Result<Option<Rubric>> {
        self.rt
            .block_on(rubrics::get(&self.pool, scope.project(), id))
    }
    fn list_rubrics(&self, project: &str) -> Result<Vec<Rubric>> {
        self.rt.block_on(rubrics::list(&self.pool, project))
    }

    // --- jobs ---
    fn create_job(&self, j: &Job) -> Result<()> {
        self.rt.block_on(jobs::create(&self.pool, j))
    }
    fn claim_job(&self, stale_before: Timestamp, kinds: &[&str]) -> Result<Option<Job>> {
        self.rt
            .block_on(jobs::claim(&self.pool, stale_before, kinds))
    }
    fn cancel_job(&self, scope: Scope<'_>, id: &str) -> Result<Option<JobCancel>> {
        self.rt
            .block_on(jobs::cancel(&self.pool, scope.project(), id))
    }
    fn create_benchmark_matrix(&self, m: &BenchmarkMatrix) -> Result<()> {
        self.rt.block_on(benchmark_matrices::insert(&self.pool, m))
    }
    fn get_benchmark_matrix(
        &self,
        scope: Scope<'_>,
        benchmark_id: &str,
        matrix_id: Option<&str>,
    ) -> Result<Option<BenchmarkMatrix>> {
        self.rt.block_on(benchmark_matrices::get(
            &self.pool,
            scope.project(),
            benchmark_id,
            matrix_id,
        ))
    }
    fn list_benchmark_matrices(
        &self,
        scope: Scope<'_>,
        benchmark_id: &str,
        limit: usize,
    ) -> Result<Vec<BenchmarkMatrix>> {
        self.rt.block_on(benchmark_matrices::list(
            &self.pool,
            scope.project(),
            benchmark_id,
            limit,
        ))
    }
    fn update_job_progress(
        &self,
        id: &str,
        progress: &str,
        fence: Option<Timestamp>,
    ) -> Result<JobProgress> {
        self.rt
            .block_on(jobs::update_progress(&self.pool, id, progress, fence))
    }
    fn renew_job_lease(&self, id: &str, fence: Timestamp) -> Result<Option<Timestamp>> {
        self.rt.block_on(jobs::renew_lease(&self.pool, id, fence))
    }
    fn finish_job(
        &self,
        id: &str,
        status: &str,
        result: &Value,
        error: Option<&str>,
        fence: Option<Timestamp>,
    ) -> Result<JobFinish> {
        self.rt
            .block_on(jobs::finish(&self.pool, id, status, result, error, fence))
    }
    fn get_job(&self, scope: Scope<'_>, id: &str) -> Result<Option<Job>> {
        self.rt.block_on(jobs::get(&self.pool, scope.project(), id))
    }
    fn list_jobs(&self, scope: Scope<'_>, status: Option<&str>, limit: usize) -> Result<Vec<Job>> {
        self.rt
            .block_on(jobs::list(&self.pool, scope.project(), status, limit))
    }

    // --- stored schedules ---
    fn create_schedule(&self, s: &Schedule) -> Result<()> {
        self.rt.block_on(schedules::create(&self.pool, s))
    }
    fn get_schedule(&self, scope: Scope<'_>, id: &str) -> Result<Option<Schedule>> {
        self.rt
            .block_on(schedules::get(&self.pool, scope.project(), id))
    }
    fn list_schedules(&self, project: &str) -> Result<Vec<Schedule>> {
        self.rt.block_on(schedules::list(&self.pool, project))
    }
    fn update_schedule(&self, scope: Scope<'_>, s: &Schedule) -> Result<bool> {
        self.rt
            .block_on(schedules::update(&self.pool, scope.project(), s))
    }
    fn delete_schedule(&self, scope: Scope<'_>, id: &str) -> Result<bool> {
        self.rt
            .block_on(schedules::delete(&self.pool, scope.project(), id))
    }
    fn due_schedules(&self, now: Timestamp) -> Result<Vec<Schedule>> {
        self.rt.block_on(schedules::due(&self.pool, now))
    }

    // --- cloud→device relay queue ---
    fn create_relay_task(&self, t: &RelayTask) -> Result<()> {
        self.rt.block_on(relay::create(&self.pool, t))
    }
    fn get_relay_task(&self, scope: Scope<'_>, id: &str) -> Result<Option<RelayTask>> {
        self.rt
            .block_on(relay::get(&self.pool, scope.project(), id))
    }
    fn find_relay_task_by_key(&self, project: &str, key: &str) -> Result<Option<RelayTask>> {
        self.rt
            .block_on(relay::find_by_key(&self.pool, project, key))
    }
    fn list_relay_tasks(
        &self,
        project: Scope<'_>,
        status: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RelayTask>> {
        let project = project.project();
        self.rt
            .block_on(relay::list(&self.pool, project, status, limit))
    }
    fn list_relay_tasks_by_action(
        &self,
        project: Scope<'_>,
        action_type: &str,
        status: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RelayTask>> {
        let project = project.project();
        self.rt.block_on(relay::list_by_action(
            &self.pool,
            project,
            action_type,
            status,
            limit,
        ))
    }
    fn lease_relay_tasks(
        &self,
        device: &str,
        capabilities: &[String],
        lease_secs: i64,
        max: usize,
    ) -> Result<Vec<RelayTask>> {
        self.rt.block_on(relay::lease(
            &self.pool,
            device,
            capabilities,
            lease_secs,
            max,
        ))
    }
    fn sweep_relay_dead(&self) -> Result<Vec<RelayTask>> {
        self.rt.block_on(relay::sweep_dead(&self.pool))
    }
    fn settle_relay_task(
        &self,
        id: &str,
        fence: Option<Timestamp>,
        outcome: &RelayOutcome,
    ) -> Result<RelaySettle> {
        self.rt
            .block_on(relay_lease::settle(&self.pool, id, fence, outcome))
    }
    fn renew_relay_lease(&self, id: &str, fence: Timestamp, lease_secs: i64) -> Result<LeaseHeld> {
        self.rt
            .block_on(relay_lease::renew(&self.pool, id, fence, lease_secs))
    }
    fn update_relay_progress(
        &self,
        id: &str,
        fence: Timestamp,
        progress: &str,
    ) -> Result<LeaseHeld> {
        self.rt.block_on(relay_lease::update_progress(
            &self.pool, id, fence, progress,
        ))
    }
    fn cancel_relay_task(&self, scope: Scope<'_>, id: &str) -> Result<Option<RelayCancel>> {
        self.rt
            .block_on(relay_lease::cancel(&self.pool, scope.project(), id))
    }

    // --- revenue + margin (profit tracking) ---
    fn insert_revenue_event(&self, ev: &RevenueEvent) -> Result<()> {
        self.rt.block_on(revenue::insert(&self.pool, ev))
    }
    fn insert_revenue_events(&self, evs: &[RevenueEvent]) -> Result<()> {
        self.rt.block_on(revenue::insert_batch(&self.pool, evs))
    }
    fn list_revenue_events(
        &self,
        project: Scope<'_>,
        since: Timestamp,
        until: Timestamp,
    ) -> Result<Vec<RevenueEvent>> {
        let project = project.project();
        self.rt
            .block_on(revenue::list(&self.pool, project, since, until))
    }
    fn reprice_revenue(
        &self,
        project: Scope<'_>,
        currency: &str,
        rate: f64,
        version: &str,
        dry_run: bool,
    ) -> Result<RepriceReport> {
        let project = project.project();
        self.rt.block_on(revenue::reprice(
            &self.pool, project, currency, rate, version, dry_run,
        ))
    }
    fn cost_by_dimension(
        &self,
        project: Scope<'_>,
        dim: &str,
        since: Timestamp,
        until: Timestamp,
    ) -> Result<Vec<CostByDimension>> {
        let project = project.project();
        self.rt.block_on(revenue::cost_by_dimension(
            &self.pool, project, dim, since, until,
        ))
    }

    // --- collective model intelligence (the shared leaderboard) ---
    fn upsert_collective_entry(&self, e: &CollectiveEntry) -> Result<()> {
        self.rt.block_on(collective::upsert(&self.pool, e))
    }
    fn delete_collective_entries(&self, contributor_id: &str) -> Result<u64> {
        self.rt
            .block_on(collective::delete(&self.pool, contributor_id))
    }
    fn list_collective_entries(&self) -> Result<Vec<CollectiveEntry>> {
        self.rt.block_on(collective::list(&self.pool))
    }
    fn purge_collective_entries_before(&self, cutoff: Timestamp) -> Result<u64> {
        self.rt
            .block_on(collective::purge_before(&self.pool, cutoff))
    }
    fn replace_collective_contribution(
        &self,
        contributor_id: &str,
        entries: &[CollectiveEntry],
        purge_before: Option<Timestamp>,
    ) -> Result<ReplaceAck> {
        self.rt.block_on(collective::replace(
            &self.pool,
            contributor_id,
            entries,
            purge_before,
        ))
    }
    fn latest_collective_receipt(&self, contributor_id: &str) -> Result<Option<Timestamp>> {
        self.rt
            .block_on(collective::latest_receipt(&self.pool, contributor_id))
    }
    fn list_collective_entries_filtered(
        &self,
        f: &CollectiveFilter,
    ) -> Result<Vec<CollectiveEntry>> {
        self.rt.block_on(collective::list_filtered(&self.pool, f))
    }

    // --- the contributor-side contribution ledger (M22) ---
    fn insert_contribution(&self, c: &ContributionRecord) -> Result<()> {
        self.rt.block_on(contributions::insert(&self.pool, c))
    }
    fn list_contributions(
        &self,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<Vec<ContributionRecord>> {
        self.rt
            .block_on(contributions::list(&self.pool, limit, cursor))
    }
    fn latest_contribution(&self, hub_url_hash: &str) -> Result<Option<ContributionRecord>> {
        self.rt
            .block_on(contributions::latest(&self.pool, hub_url_hash))
    }

    // --- prompt registry (M10) ---
    fn create_prompt(&self, p: &Prompt) -> Result<()> {
        self.rt.block_on(prompts::create(&self.pool, p))
    }
    fn update_prompt(&self, p: &Prompt) -> Result<()> {
        self.rt.block_on(prompts::update(&self.pool, p))
    }
    fn get_prompt(&self, project: &str, name: &str) -> Result<Option<Prompt>> {
        self.rt.block_on(prompts::get(&self.pool, project, name))
    }
    fn get_prompt_by_id(&self, scope: Scope<'_>, id: &str) -> Result<Option<Prompt>> {
        self.rt
            .block_on(prompts::get_by_id(&self.pool, scope.project(), id))
    }
    fn list_prompts(&self, project: &str) -> Result<Vec<Prompt>> {
        self.rt.block_on(prompts::list(&self.pool, project))
    }
    fn create_prompt_version(&self, v: &PromptVersion) -> Result<()> {
        self.rt.block_on(prompts::create_version(&self.pool, v))
    }
    fn get_prompt_version(
        &self,
        scope: Scope<'_>,
        prompt_id: &str,
        version: u32,
    ) -> Result<Option<PromptVersion>> {
        self.rt.block_on(prompts::get_version(
            &self.pool,
            scope.project(),
            prompt_id,
            version,
        ))
    }
    fn list_prompt_versions(
        &self,
        scope: Scope<'_>,
        prompt_id: &str,
    ) -> Result<Vec<PromptVersion>> {
        self.rt.block_on(prompts::list_versions(
            &self.pool,
            scope.project(),
            prompt_id,
        ))
    }

    // --- the relay device fleet (M18, see [`devices`]) ---
    fn create_device(&self, d: &Device) -> Result<()> {
        self.rt.block_on(devices::create(&self.pool, d))
    }
    fn get_device(&self, scope: Scope<'_>, id: &str) -> Result<Option<Device>> {
        self.rt
            .block_on(devices::get(&self.pool, scope.project(), id))
    }
    fn list_devices(&self, project: Scope<'_>) -> Result<Vec<Device>> {
        let project = project.project();
        self.rt.block_on(devices::list(&self.pool, project))
    }
    fn find_device_by_key_prefix(&self, prefix: &str) -> Result<Option<Device>> {
        self.rt
            .block_on(devices::find_by_key_prefix(&self.pool, prefix))
    }
    fn touch_device(
        &self,
        id: &str,
        capabilities: &[String],
        agent_version: Option<&str>,
    ) -> Result<()> {
        self.rt
            .block_on(devices::touch(&self.pool, id, capabilities, agent_version))
    }
    fn revoke_device(&self, scope: Scope<'_>, id: &str) -> Result<bool> {
        self.rt
            .block_on(devices::revoke(&self.pool, scope.project(), id))
    }
    fn count_eligible_devices(&self, action_type: &str) -> Result<DeviceEligibility> {
        self.rt
            .block_on(devices::count_eligible(&self.pool, action_type))
    }

    // --- alert ledger + routing (M3) ---
    fn insert_alert_dedup(
        &self,
        a: &Alert,
        cooldown: std::time::Duration,
    ) -> Result<AlertAdmission> {
        self.rt
            .block_on(alerts::insert_dedup(&self.pool, a, cooldown))
    }
    fn mark_delivery(&self, alert_id: &str, d: &Delivery) -> Result<bool> {
        self.rt
            .block_on(alerts::mark_delivery(&self.pool, alert_id, d))
    }
    fn list_alerts(&self, f: &AlertFilter) -> Result<Vec<Alert>> {
        self.rt.block_on(alerts::list(&self.pool, f))
    }
    fn get_alert(&self, scope: Scope<'_>, id: &str) -> Result<Option<Alert>> {
        self.rt
            .block_on(alerts::get(&self.pool, scope.project(), id))
    }
    fn ack_alert(&self, scope: Scope<'_>, id: &str, by: &str, at: Timestamp) -> Result<bool> {
        self.rt
            .block_on(alerts::ack(&self.pool, scope.project(), id, by, at))
    }
    fn attach_alert_resolution(
        &self,
        scope: Scope<'_>,
        id: &str,
        resolution: &Value,
    ) -> Result<bool> {
        self.rt.block_on(alerts::attach_resolution(
            &self.pool,
            scope.project(),
            id,
            resolution,
        ))
    }

    fn create_alert_channel(&self, c: &AlertChannel) -> Result<()> {
        self.rt.block_on(alert_channels::create(&self.pool, c))
    }
    fn get_alert_channel(&self, scope: Scope<'_>, id: &str) -> Result<Option<AlertChannel>> {
        self.rt
            .block_on(alert_channels::get(&self.pool, scope.project(), id))
    }
    fn list_alert_channels(&self, project: Scope<'_>) -> Result<Vec<AlertChannel>> {
        let project = project.project();
        self.rt.block_on(alert_channels::list(&self.pool, project))
    }
    fn delete_alert_channel(&self, scope: Scope<'_>, id: &str) -> Result<bool> {
        self.rt
            .block_on(alert_channels::delete(&self.pool, scope.project(), id))
    }
    fn rotate_alert_channel_secret(
        &self,
        scope: Scope<'_>,
        id: &str,
        new_secret_hash: &str,
        prev_valid_until: Timestamp,
    ) -> Result<Option<AlertChannel>> {
        self.rt.block_on(alert_channels::rotate_secret(
            &self.pool,
            scope.project(),
            id,
            new_secret_hash,
            prev_valid_until,
        ))
    }

    // --- the human verdict ledger + calibration history (M11) ---
    fn insert_label(&self, l: &Label) -> Result<()> {
        self.rt.block_on(labels::insert(&self.pool, l))
    }
    fn list_labels(&self, f: &LabelFilter) -> Result<Vec<Label>> {
        self.rt.block_on(labels::list(&self.pool, f))
    }
    fn labels_for_dataset(&self, scope: Scope<'_>, dataset_id: &str) -> Result<Vec<Label>> {
        self.rt
            .block_on(labels::for_dataset(&self.pool, scope.project(), dataset_id))
    }
    fn insert_calibration(&self, c: &CalibrationRecord) -> Result<()> {
        self.rt.block_on(calibrations::insert(&self.pool, c))
    }
    fn latest_calibration(
        &self,
        project: &str,
        rubric_id: Option<&str>,
        judge: &str,
        dimension: Option<&str>,
    ) -> Result<Option<CalibrationRecord>> {
        self.rt.block_on(calibrations::latest(
            &self.pool,
            project,
            rubric_id,
            judge,
            dimension,
            calibrations::Measured::Human,
        ))
    }
    fn list_calibrations(
        &self,
        project: Scope<'_>,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<Vec<CalibrationRecord>> {
        let project = project.project();
        self.rt
            .block_on(calibrations::list(&self.pool, project, limit, cursor))
    }

    // --- label sessions ---
    fn insert_label_session(&self, s: &lighttrack_core::LabelSession) -> Result<()> {
        self.rt.block_on(label_sessions::insert(&self.pool, s))
    }
    fn get_label_session(
        &self,
        scope: Scope<'_>,
        id: &str,
    ) -> Result<Option<lighttrack_core::LabelSession>> {
        self.rt
            .block_on(label_sessions::get(&self.pool, scope.project(), id))
    }
    fn list_label_sessions(
        &self,
        scope: Scope<'_>,
        limit: usize,
    ) -> Result<Vec<lighttrack_core::LabelSession>> {
        self.rt
            .block_on(label_sessions::list(&self.pool, scope.project(), limit))
    }
    fn finish_label_session(
        &self,
        scope: Scope<'_>,
        id: &str,
        end: &lighttrack_core::SessionEnd,
    ) -> Result<bool> {
        self.rt
            .block_on(label_sessions::finish(&self.pool, scope.project(), id, end))
    }

    // --- judge forge ---
    fn insert_label_split(&self, s: &lighttrack_core::LabelSplit) -> Result<()> {
        self.rt.block_on(judge_forge::insert_split(&self.pool, s))
    }
    fn get_label_split(
        &self,
        scope: Scope<'_>,
        id: &str,
    ) -> Result<Option<lighttrack_core::LabelSplit>> {
        self.rt
            .block_on(judge_forge::get_split(&self.pool, scope.project(), id))
    }
    fn list_label_splits(
        &self,
        scope: Scope<'_>,
        rubric_id: &str,
        limit: usize,
    ) -> Result<Vec<lighttrack_core::LabelSplit>> {
        self.rt.block_on(judge_forge::list_splits(
            &self.pool,
            scope.project(),
            rubric_id,
            limit,
        ))
    }
    fn unseal_label_split(
        &self,
        scope: Scope<'_>,
        id: &str,
        unseal: &lighttrack_core::SplitUnseal,
    ) -> Result<bool> {
        self.rt
            .block_on(judge_forge::unseal(&self.pool, scope.project(), id, unseal))
    }
    fn accept_label_split(&self, scope: Scope<'_>, id: &str, rubric_id: &str) -> Result<bool> {
        self.rt.block_on(judge_forge::accept(
            &self.pool,
            scope.project(),
            id,
            rubric_id,
        ))
    }
    fn insert_judge_trial(&self, t: &lighttrack_core::JudgeTrial) -> Result<()> {
        self.rt.block_on(judge_forge::insert_trial(&self.pool, t))
    }
    fn list_judge_trials(
        &self,
        scope: Scope<'_>,
        split_id: &str,
    ) -> Result<Vec<lighttrack_core::JudgeTrial>> {
        self.rt.block_on(judge_forge::list_trials(
            &self.pool,
            scope.project(),
            split_id,
        ))
    }

    // --- use-case registry ---
    fn upsert_use_case(&self, u: &UseCase) -> Result<()> {
        self.rt.block_on(use_cases::upsert(&self.pool, u))
    }
    fn get_use_case(&self, project: &str, key: &str) -> Result<Option<UseCase>> {
        self.rt.block_on(use_cases::get(&self.pool, project, key))
    }
    fn list_use_cases(&self, project: &str) -> Result<Vec<UseCase>> {
        self.rt.block_on(use_cases::list(&self.pool, project))
    }
    fn delete_use_case(&self, project: &str, key: &str) -> Result<bool> {
        self.rt
            .block_on(use_cases::delete(&self.pool, project, key))
    }
    fn observed_use_case_names(
        &self,
        project: &str,
        since: Option<&str>,
    ) -> Result<Vec<(String, u64, Vec<String>)>> {
        self.rt
            .block_on(use_cases::observed(&self.pool, project, since))
    }

    fn list_benchmarks_for_use_case(&self, project: &str, key: &str) -> Result<Vec<Benchmark>> {
        self.rt
            .block_on(use_case_evidence::benchmarks_for(&self.pool, project, key))
    }
    fn use_case_evidence(&self, project: &str) -> Result<Vec<UseCaseEvidenceRow>> {
        self.rt
            .block_on(use_case_evidence::latest(&self.pool, project))
    }

    // --- eval corpus lineage (M24) ---
    fn fork_dataset(&self, scope: Scope<'_>, id: &str) -> Result<Dataset> {
        self.rt
            .block_on(dataset_lineage::fork(&self.pool, scope.project(), id))
    }
    fn import_dataset_items(
        &self,
        scope: Scope<'_>,
        dataset_id: &str,
        spec: &lighttrack_core::ImportSpec,
    ) -> Result<u32> {
        self.rt.block_on(dataset_lineage::import(
            &self.pool,
            scope.project(),
            dataset_id,
            spec,
        ))
    }
    fn list_dataset_versions(&self, scope: Scope<'_>, name: &str) -> Result<Vec<Dataset>> {
        self.rt
            .block_on(dataset_lineage::versions(&self.pool, scope.project(), name))
    }

    // --- tool calls (mcp-forge) ---
    fn insert_tool_calls(&self, calls: &[lighttrack_core::ToolCall]) -> Vec<Result<()>> {
        self.rt.block_on(tool_calls::insert(&self.pool, calls))
    }
    fn list_tool_calls(
        &self,
        project: Scope<'_>,
        filter: &lighttrack_store::ToolCallFilter,
        limit: usize,
    ) -> Result<lighttrack_store::ToolCallPage> {
        self.rt.block_on(tool_calls::list(
            &self.pool,
            project.project(),
            filter,
            limit,
        ))
    }
    fn tool_call_stats(
        &self,
        project: Scope<'_>,
        filter: &lighttrack_store::ToolCallFilter,
    ) -> Result<Vec<lighttrack_core::ToolCallStats>> {
        self.rt
            .block_on(tool_calls::stats(&self.pool, project.project(), filter))
    }
    fn trace_tool_calls(
        &self,
        project: Scope<'_>,
        trace_id: &str,
    ) -> Result<Vec<lighttrack_core::ToolCall>> {
        self.rt.block_on(tool_calls::for_trace(
            &self.pool,
            project.project(),
            trace_id,
        ))
    }
    // --- the outcome ledger (track residue, M32) ---
    fn insert_outcome(&self, o: &lighttrack_core::Outcome) -> Result<()> {
        self.rt.block_on(outcomes::insert(&self.pool, o))
    }
    fn list_outcomes(
        &self,
        f: &lighttrack_core::OutcomeFilter,
    ) -> Result<Vec<lighttrack_core::Outcome>> {
        self.rt.block_on(outcomes::list(&self.pool, f))
    }
    fn count_outcomes_by_signal(
        &self,
        scope: Scope<'_>,
        f: &lighttrack_core::OutcomeFilter,
    ) -> Result<Vec<lighttrack_core::OutcomeSignalCount>> {
        self.rt
            .block_on(outcomes::count_by_signal(&self.pool, scope.project(), f))
    }
    fn put_outcome_policy(&self, p: &lighttrack_core::OutcomePolicy) -> Result<()> {
        self.rt.block_on(outcome_policies::put(&self.pool, p))
    }
    fn get_outcome_policy(
        &self,
        project: &str,
        name: &str,
        version: Option<u32>,
    ) -> Result<Option<lighttrack_core::OutcomePolicy>> {
        self.rt
            .block_on(outcome_policies::get(&self.pool, project, name, version))
    }
    fn list_outcome_policies(
        &self,
        scope: Scope<'_>,
    ) -> Result<Vec<lighttrack_core::OutcomePolicy>> {
        self.rt
            .block_on(outcome_policies::list(&self.pool, scope.project()))
    }
    fn latest_outcome_calibration(
        &self,
        project: &str,
        rubric_id: Option<&str>,
        judge: &str,
        dimension: Option<&str>,
    ) -> Result<Option<CalibrationRecord>> {
        self.rt.block_on(calibrations::latest(
            &self.pool,
            project,
            rubric_id,
            judge,
            dimension,
            calibrations::Measured::Outcome,
        ))
    }
    // --- failure modes (M34) ---
    fn insert_failure_taxonomy(&self, t: &lighttrack_core::FailureTaxonomy) -> Result<()> {
        self.rt.block_on(failure_taxonomies::insert(&self.pool, t))
    }
    fn update_failure_taxonomy(&self, t: &lighttrack_core::FailureTaxonomy) -> Result<bool> {
        self.rt
            .block_on(failure_taxonomies::update_draft(&self.pool, t))
    }
    fn freeze_failure_taxonomy(
        &self,
        scope: Scope<'_>,
        id: &str,
        at: Timestamp,
        by: &str,
    ) -> Result<bool> {
        self.rt.block_on(failure_taxonomies::freeze(
            &self.pool,
            scope.project(),
            id,
            at,
            by,
        ))
    }
    fn get_failure_taxonomy(
        &self,
        scope: Scope<'_>,
        id: &str,
    ) -> Result<Option<lighttrack_core::FailureTaxonomy>> {
        self.rt
            .block_on(failure_taxonomies::get(&self.pool, scope.project(), id))
    }
    fn list_failure_taxonomies(
        &self,
        scope: Scope<'_>,
        status: Option<lighttrack_core::TaxonomyStatus>,
    ) -> Result<Vec<lighttrack_core::FailureTaxonomy>> {
        self.rt.block_on(failure_taxonomies::list(
            &self.pool,
            scope.project(),
            status,
        ))
    }
    fn upsert_trace_screens(
        &self,
        screens: &[lighttrack_core::TraceScreen],
    ) -> Result<Vec<String>> {
        self.rt.block_on(trace_screens::upsert(&self.pool, screens))
    }
    fn list_trace_screens(
        &self,
        f: &lighttrack_store::TraceScreenFilter,
    ) -> Result<Vec<lighttrack_core::TraceScreen>> {
        self.rt.block_on(trace_screens::list(&self.pool, f))
    }
    fn upsert_trace_annotations(
        &self,
        annotations: &[lighttrack_core::TraceAnnotation],
    ) -> Result<Vec<String>> {
        self.rt
            .block_on(trace_annotations::upsert(&self.pool, annotations))
    }
    fn list_trace_annotations(
        &self,
        f: &lighttrack_store::TraceAnnotationFilter,
    ) -> Result<Vec<lighttrack_core::TraceAnnotation>> {
        self.rt.block_on(trace_annotations::list(&self.pool, f))
    }
    fn tagged_traces(
        &self,
        project: &str,
        taxonomy_id: &str,
    ) -> Result<lighttrack_store::TaggedTraces> {
        self.rt
            .block_on(trace_annotations::tagged(&self.pool, project, taxonomy_id))
    }
}
