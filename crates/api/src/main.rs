//! LightTrack API — ingest + query + project/key/limit management, scoring, benchmarks, jobs.
//!
//! This file is wiring only: build the store + price book, build the router, serve. Handlers live
//! in per-domain modules (`events`, `scores`, `prices`, `datasets`, `rubrics`, `benchmarks`,
//! `jobs`, `projects`, `limits`); shared plumbing in `state`, `error`, `guards`, `auth`.
//!
//! Routes:
//!   GET  /health                        operator rollup: `ok`, or 503 naming the red member
//!   GET  /health/live                   liveness: is this PROCESS wedged (observes nothing else)
//!   GET  /health/ready                  readiness: can this pod serve (observes the real store)
//!   GET  /health                         liveness + the store backend's declared surfaces
//!   GET  /openapi.json                   this deployment's OpenAPI 3.1 description, generated from
//!                                        `lighttrack-contract` (unauthenticated: it describes the
//!                                        API's shape, never anyone's data)
//!   GET  /v1/capabilities                what this deployment's store backend serves, and what
//!                                        it answers 501 for (any authenticated principal)
//!   POST /v1/events                      ingest one event (cost computed; limits evaluated)
//!   GET  /v1/ingest/status               load-shedding view: in-flight depth + shed/timeout counts
//!   GET  /v1/storage/status              (admin) disk accounting per table + index, the store's own
//!                                        per-family latency, and the maintenance flight recorder —
//!                                        including the passes that were DEFERRED. Retention is
//!                                        deliberately unbounded (operator 2026-08-24); this is where
//!                                        that growth is visible. See docs/ARCHITECTURE.md §12.
//!   POST /v1/events/batch                ingest an array; per-item accepted|rejected|invalid (HTTP 200)
//!   GET  /v1/events?project=&limit=&since=&until=&provider=&model=&trace_id=&name=
//!                  &status=&tag=&meta=&min_cost=&count=&cursor=
//!                                        keyset pagination: next page cursor in `X-Next-Cursor`;
//!                                        `count=1` also returns `X-Total-Count` (whole match set).
//!                                        `meta` is `key` or `key=value` (metadata predicate).
//!                                        Backends without the extended predicates answer 501
//!                                        `unsupported` rather than silently ignoring a filter.
//!   GET  /v1/events/{id}
//!   POST /v1/traces                      OTLP/HTTP JSON export: OTel GenAI spans -> events (see `otlp`)
//!   GET  /v1/traces?project=&limit=     list traces (rollups grouped by trace_id)
//!   GET  /v1/traces/{id}                 one trace: totals + span tree + scores within it
//!   POST /v1/traces/{id}/score           score a whole trace (anchored to its root span)
//!   GET  /v1/tool-calls[/stats]          observed MCP tool calls (OTLP tool spans), per-tool stats
//!   GET  /v1/costs?project=&since=&until=
//!   GET  /v1/usecases?project=&since=   use-case rollup: usage+cost by name×provider×model, windowed
//!   POST /v1/scores  GET /v1/scores?project=&limit=[&run=]   (`run` = one benchmark run's cases)
//!   GET  /v1/scores?needs_review=1                          verdicts a human should look at (M11)
//!   POST /v1/labels  GET /v1/labels?project=&subject=&rubric_id=&cursor=   human verdict ledger
//!   GET  /v1/datasets/{id}/labels                            a golden set's grades, joined
//!   POST /v1/calibrations  GET /v1/calibrations?project=     judge-human agreement history
//!   POST /v1/calibrations/compute     server-side calibration from stored verdicts + labels
//!   GET  /v1/judges/trust?project=&rubric_id=&judge=         trusted | untrusted | unknown
//!   POST|GET /v1/label-sessions  GET .../{id}  GET .../{id}/next  POST .../{id}/finish   a label sprint's queue
//!   POST /v1/label-splits  GET .../{id}  POST .../{id}/unseal  POST .../{id}/accept   a judge's labels cut in two; the sealed half read once
//!   GET  /v1/label-splits/{id}/items   the train half as a candidate judge may see it (no labels, no verdicts)
//!   POST|GET /v1/judge-trials          candidates tried on a split's train half
//!   GET  /v1/prices  PUT /v1/prices/{provider}/{model}
//!   .../datasets .../rubrics .../benchmarks .../jobs            (see modules)
//!   GET  /v1/benchmarks/{id}/gate         CI-gate verdict from the latest finished run
//!   POST|GET /v1/benchmarks/{id}/matrices  GET .../matrices/{matrix_id|latest}   a comparison's cross-target verdict
//!   GET  /v1/benchmarks/{id}/regression?run=&against=   per-dimension deltas, flipped cases, failure families
//!   GET  /v1/benchmarks/{id}/corrected?matrix=&baseline=   each target's pass rate restated from human labels
//!                                        (pass|regressed|no_baseline|no_runs + run_id/mean/baseline/n)
//!   POST /v1/projects/{id}/prompts  GET /v1/projects/{id}/prompts          prompt registry
//!   GET  /v1/projects/{id}/prompts/{name}?label=production|version=N       runtime fetch by label
//!   PUT  /v1/projects/{id}/prompts/{name}                                  link/unlink its gating benchmark
//!   POST /v1/projects/{id}/prompts/{name}/versions                         new version (auto-benchmarks)
//!   POST /v1/projects/{id}/prompts/{name}/promote                          label promote (regression-gated)
//!   PUT  /v1/projects/{id}/prompts/{name}/canary                           set/clear the online canary policy
//!   GET  /v1/quality/prompts?project=&since=&until=&rubric_id=           per-served-version quality
//!   POST /v1/projects  GET /v1/projects   POST /v1/projects/{id}/keys
//!   PUT  /v1/projects/{id}                update name/enabled/redaction/collective_opt_in (admin);
//!                                        a redaction change is enforced on the NEXT ingested event
//!   GET  /v1/projects/{id}/redaction     what the ingest boundary did to the stored rows (M9)
//!   POST /v1/projects/{id}/limits  GET /v1/projects/{id}/limits
//!   PUT  /v1/limits/{id}  DELETE /v1/limits/{id}   update (incl. enable/disable) or remove a rule
//!   POST /v1/projects/{id}/margin-policies  GET  /v1/projects/{id}/margin-policies
//!   DELETE /v1/projects/{id}/margin-policies/{pid}   standing margin guardrails (admin)
//!   GET  /v1/limits/status?project=      evaluate limits -> throttle flag + per-rule status, plus a
//!                                        `rejected` block (count + est_missed_cost_usd + window) of
//!                                        429'd ingest attempts per breached rule. That ledger is
//!                                        best-effort and process-local: it lives in memory, resets on
//!                                        restart, and rolls entries off after 24h (rejected events are
//!                                        never stored — that would corrupt the usage/cost rollups).
//!   GET  /v1/limits/usage?project=&by=&window=&limit=
//!   GET  /v1/limits/preview?project=&metric=&window=&threshold=&action=&warn_at=&scope=&over=
//!                                        replay a CANDIDATE cap over stored traffic (read-only)
//!                                        rolling usage grouped by ONE scope dimension
//!                                        (api_key | customer | model | provider | name), each row
//!                                        carrying the scoped rules that bind it. Answers "which key
//!                                        is spending" BEFORE a cap trips, and "which key drove this
//!                                        breach" after — over the API, not only via an alert channel.
//!                                        501 `unsupported` on backends without the grouped query.
//!   POST /v1/jobs                        enqueue any job kind (admin; payload validated per kind)
//!   POST/GET /v1/projects/{id}/schedules  stored recurrence: a job kind + payload on an interval
//!   GET  /v1/schedules                   every recurring workload in this deployment (admin)
//!   PUT/DELETE /v1/schedules/{id}         patch (incl. enable/disable) or remove a schedule
//!   GET  /v1/schedules/{id}/runs          the jobs one schedule has produced
//!   POST /v1/relay/tasks                 enqueue a device task (GET ?project=&status=&limit= lists)
//!   GET  /v1/relay/tasks/{id}             task status/result (the originating app polls this)
//!   POST /v1/relay/devices               enrol a device (admin; the key is shown ONCE, never on MCP)
//!   GET  /v1/relay/devices               the fleet + liveness (admin)
//!   DELETE /v1/relay/devices/{id}         revoke a device (admin)
//!   POST /v1/relay/lease                 device: lease due tasks (device key; outbound-only).
//!                                        Answers { tasks, lease_secs, renew_secs } — the TTL is
//!                                        detection latency now, not "how long a run may take"
//!   POST /v1/relay/tasks/{id}/renew       device: heartbeat, fenced (409 = stop, you lost it)
//!   POST /v1/relay/tasks/{id}/progress    device: liveness detail, fenced
//!   POST /v1/relay/tasks/{id}/cancel      stop a queued/leased task (own project key or admin)
//!   POST /v1/relay/tasks/{id}/result      device: report succeeded | failed | deferred, fenced
//!   GET  /v1/relay/actions?project=&limit=   the action fingerprint ledger, derived from the settle
//!                                        events: action_type × prompt_sha256, first/last seen, run
//!                                        and error counts, and how many runs a judge can read
//!   POST /v1/relay/actions/{action_type}/dataset   (admin) snapshot that action's succeeded runs
//!                                        (payload → input, result → output) into a dataset, so a
//!                                        benchmark can gate the next prompt edit. A namespaced
//!                                        action_type percent-encodes its `/`.
//!   POST /v1/revenue                     record revenue (manual / billing sync) for profit tracking
//!   POST /v1/revenue/reprice?currency=&rate=&dry_run=  restate 1:1-fallback rows at a real rate
//!   GET  /v1/margin?by=customer|product&since=&until=&below=<pct>   revenue − LLM cost rollup
//!   GET  /v1/margin/trend?by=&days=&top=   per-day revenue/cost/margin series per customer/product
//!   GET  /v1/margin/customer/{id}?since=&until=   one customer's revenue+cost by model & use-case
//!   GET  /v1/margin/simulate?by=&price_per_mtok=&flat_monthly=&since=&until=   pricing what-if (read-only)
//!   GET  /v1/forecast?project=&by=&horizon=&lookback=   projected spend/budget-breach + margin-erosion + pre-emptive alerts
//!        The same alerts also fire on a schedule with no request involved when
//!        LIGHTTRACK_FORECAST_SWEEP_SECS is set (off by default; see `forecast_sweep`).
//!        LIGHTTRACK_PROMPT_CANARY_SWEEP_SECS likewise arms the served-version canary
//!        (off by default; see `prompt_canary_sweep`).
//!   POST /v1/billing/{provider}/webhook?project=   signed Stripe/Polar webhook → revenue (unauth; HMAC)
//!   GET  /v1/collective/digest?min_cases=     build this instance's privacy-safe model digest (admin)
//!   POST /v1/collective/ingest                hub: accept a contributor's digest (gated; off default)
//!   GET  /v1/collective/leaderboard?task_type=&provider=&judge=   merged real-world model leaderboard
//!   DEL  /v1/collective/contribution        withdraw this source's contributed entries
//!                                           (?all=1: withdraw OURS from every ledgered hub, admin)
//!   POST /v1/collective/contribute            push our digest to a hub + record the ack (admin)
//!   GET  /v1/collective/contributions         the contribution ledger: what we sent, and what came back (admin)
//!
//! Env: LIGHTTRACK_BIND, LIGHTTRACK_DB, LIGHTTRACK_DATABASE_URL, LIGHTTRACK_PRICING,
//!      LIGHTTRACK_MAX_TS_SKEW_SECS (symmetric client-`ts` skew bound in seconds; 0 = disable the
//!        check entirely; unset = the asymmetric defaults below),
//!      LIGHTTRACK_MAX_TS_SKEW_FUTURE_SECS (max seconds `ts` may lead server time; default 300),
//!      LIGHTTRACK_MAX_TS_SKEW_PAST_SECS (max seconds `ts` may lag server time; default 7 days),
//!      LIGHTTRACK_REDACTION_CACHE_TTL_SECS (staleness bound on the per-project redaction-policy
//!        cache; default 60, 0 = never cache),
//!      LIGHTTRACK_MAX_BODY_BYTES (single-event ingest body cap → 413; default 2 MiB),
//!      LIGHTTRACK_MAX_BATCH (max items per POST /v1/events/batch; default 500),
//!      LIGHTTRACK_MAX_BATCH_BODY_BYTES (batch ingest body cap → 413; default 8 MiB),
//!      LIGHTTRACK_INGEST_MAX_INFLIGHT (bounded in-flight ingest; over it → 503 `overloaded` +
//!        Retry-After, distinct from the 429 `rate_limited` that means "over budget"; default 64,
//!        0 = unbounded),
//!      LIGHTTRACK_INGEST_TIMEOUT_SECS (ingest deadline → 504 `timeout`; default 10, 0 = off),
//!      LIGHTTRACK_INGEST_RETRY_AFTER_SECS (Retry-After advertised when shedding; default 1),
//!      LIGHTTRACK_AUTH_MODE (dev|enforced), LIGHTTRACK_ADMIN_KEY,
//!      LIGHTTRACK_ALLOW_UNAUTHENTICATED (the ONE way to start an unenforced instance; its value is
//!        a sentence, not a flag, so it cannot be set by accident — see `credential_boundary`),
//!      LIGHTTRACK_AUTH_MAX_FAILURES (failed credential attempts one source may make per window
//!        before it is refused with 429 `rate_limited` + Retry-After; default 10, 0 = off),
//!      LIGHTTRACK_AUTH_FAILURE_WINDOW_SECS (that window; default 60),
//!      LIGHTTRACK_AUTH_THROTTLE_MAX_SOURCES (bound on tracked sources; default 4096),
//!      LIGHTTRACK_AUTH_TRUSTED_PROXY_HOPS (trust X-Forwarded-For from this many proxies in front of
//!        the instance; default 0 = never — an untrusted XFF both evades and poisons the throttle),
//!      LIGHTTRACK_RELAY_DEVICE_KEY (DEPRECATED shared single-device relay key — enrol devices via
//!        POST /v1/relay/devices instead; kept as an all-capability fallback for one release),
//!      LIGHTTRACK_RELAY_UNROUTABLE_SECS (how long a queued task with no eligible device waits
//!        before the sweep raises relay_task_unroutable; default 900, 0 = off),
//!      LIGHTTRACK_RELAY_FLAT_COST_USD (fixed cost stamped per relay run event; default 1.0),
//!      LIGHTTRACK_ALERT_WEBHOOK / LIGHTTRACK_ALERT_NTFY / LIGHTTRACK_ALERT_COOLDOWN_SECS (see alerts),
//!      LIGHTTRACK_FORECAST_SWEEP_SECS (cadence of the scheduled budget-ETA / margin-erosion alert
//!        sweep; unset or 0 = off, floor 60s), LIGHTTRACK_FORECAST_SWEEP_HORIZON /
//!        LIGHTTRACK_FORECAST_SWEEP_LOOKBACK (projection shape; default 14/14 days),
//!      LIGHTTRACK_SCHEDULE_SWEEP_SECS (cadence of the stored-schedule sweep, which also reaps
//!        dead relay leases; default 60, floor 10, 0 = off — stored schedules then never fire),
//!      LIGHTTRACK_MAINTENANCE_SECS (how often the quiet-window maintenance gate is evaluated;
//!        default 300, floor 30, 0 = no maintenance at all — the journal and the freelist then grow
//!        unattended), LIGHTTRACK_MAINTENANCE_MIN_INTERVAL_SECS (minimum spacing between passes;
//!        default 900), LIGHTTRACK_MAINTENANCE_STALE_SECS (how long deferral may continue before a
//!        reduced-chunk pass is accepted against light traffic; default 3600),
//!        LIGHTTRACK_MAINTENANCE_WAL_HARD_BYTES (journal size that is itself the harm, past which a
//!        pass runs regardless of activity; default 64 MiB),
//!      LIGHTTRACK_BENCH_WEBHOOK (benchmark-run completion webhook; falls back to LIGHTTRACK_ALERT_WEBHOOK),
//!      LIGHTTRACK_LOG (level or full tracing filter directive; default `info`, falls back to RUST_LOG),
//!      LIGHTTRACK_LOG_FORMAT (json — the default, one indexed JSON object per line on stdout — | text),
//!      LIGHTTRACK_REDACT_INGEST (unset/all = scrub PII from every project — the DEFAULT since D14 —
//!        | off = store client text verbatim | csv of project_ids = scrub only those; see redact),
//!      LIGHTTRACK_COLLECTIVE_ID (opaque source id — hashed before contribution),
//!      LIGHTTRACK_COLLECTIVE_ACCEPT (1|true — this instance is a leaderboard hub; off by default),
//!      LIGHTTRACK_COLLECTIVE_ALLOW_ANON (1|true — hub accepts keyless pushes under one shared
//!        `anonymous` identity; off by default, a keyless push is otherwise refused),
//!      LIGHTTRACK_COLLECTIVE_MIN_CASES (hub-enforced k-anonymity floor; default 5, clamp ≥1),
//!      LIGHTTRACK_COLLECTIVE_DISPLAY_FLOOR (merged rows below this many cases are flagged
//!        low_confidence; default 30),
//!      LIGHTTRACK_MODEL_ALIASES (model-identity normalization table; default config/pricing.json,
//!      whose per-model `aliases` lists are the declared collapses since M8).

mod access_layer;
mod alerts;
mod alerts_canary;
mod alerts_relay;
mod auth;
mod auth_scopes;
mod auth_throttle;
mod baseline_view;
mod benchmark_matrices;
mod benchmarks;
mod benchmarks_corrected;
mod benchmarks_regression;
mod benchmarks_target;
mod billing;
mod calibration_baseline;
mod calibration_interval;
mod calibrations_compute;
mod calibrations_repeat;
mod capabilities;
mod collective;
mod collective_auto;
mod costs_unpriced;
mod credential_boundary;
mod datasets;
mod datasets_lineage;
mod difficulty_input;
mod error;
mod events;
mod events_admission;
mod events_batch;
mod events_query;
mod events_validate;
mod events_validate_usage;
mod forecast;
mod forecast_alerts;
mod forecast_sweep;
mod guards;
mod health;
mod http;
mod idempotency;
mod ingest_proximity;
mod jobs;
mod jobs_enqueue;
mod json_envelope;
mod judge_forge;
mod judge_forge_accept;
mod judge_forge_model;
mod judge_forge_pairs;
mod judge_forge_trials;
mod judges;
mod label_sessions;
mod label_sessions_queue;
mod label_sessions_result;
mod labels;
mod labels_promote;
mod limits;
mod limits_preview;
mod limits_replay;
mod limits_usage;
mod logging;
mod loopback;
mod margin_guardrails;
mod margin_policies;
mod openapi;
mod otlp;
mod policy_cache;
mod prices;
mod prices_fill;
mod projects;
mod projects_keys;
mod prompt_canary_sweep;
mod prompts;
mod prompts_canary;
mod prompts_gate;
mod quality;
mod redact;
mod redaction;
mod rejections;
mod relay;
mod relay_actions;
mod relay_devices;
mod relay_lease;
mod relay_result;
mod relay_unroutable;
mod replay;
mod revenue;
mod revenue_reprice;
mod rollup;
mod rubrics;
mod schedule_migrate;
mod schedule_sweep;
mod schedules;
mod schema_registry;
mod scores;
mod scores_review;
mod shed;
mod state;
mod storage;
mod store_select;
mod tool_calls;
mod traces;
mod traces_score;
mod ui;
mod use_case_evidence;
mod use_cases;

#[cfg(test)]
mod tests_access_matrix;
#[cfg(test)]
mod tests_access_probe;
#[cfg(test)]
mod tests_auth_throttle;
#[cfg(test)]
mod tests_auth_throttle_proxy;
#[cfg(test)]
mod tests_benchmark_matrices;
#[cfg(test)]
mod tests_capabilities;
#[cfg(test)]
mod tests_collective;
#[cfg(test)]
mod tests_contribute;
#[cfg(test)]
mod tests_corrected;
#[cfg(test)]
mod tests_dev_mode;
#[cfg(test)]
mod tests_erosion_observed_days;
#[cfg(test)]
mod tests_escalation_tightens;
#[cfg(test)]
mod tests_eval_targets;
#[cfg(test)]
mod tests_forecast;
#[cfg(test)]
mod tests_guardrail_birth;
#[cfg(test)]
mod tests_health;
#[cfg(test)]
mod tests_ingest;
#[cfg(test)]
mod tests_ingest_usage;
#[cfg(test)]
mod tests_kappa_interval;
#[cfg(test)]
mod tests_lab;
#[cfg(test)]
mod tests_limit_scope;
#[cfg(test)]
mod tests_limit_scope_family;
#[cfg(test)]
mod tests_limits_preview;
#[cfg(test)]
mod tests_margin_policy;
#[cfg(test)]
mod tests_persistence_class;
#[cfg(test)]
mod tests_query_identity;
#[cfg(test)]
mod tests_redaction;
#[cfg(test)]
mod tests_relay;
#[cfg(test)]
mod tests_rollup;
#[cfg(test)]
mod tests_schedules;
#[cfg(test)]
mod tests_scope;
#[cfg(test)]
mod tests_storage;
#[cfg(test)]
mod tests_tenancy;
#[cfg(test)]
mod tests_traces;
#[cfg(test)]
mod tests_unpriced;
#[cfg(test)]
mod tests_unreported_usage;
#[cfg(test)]
mod tests_use_case_evidence;
#[cfg(test)]
mod tests_verdict_identity;

// Failure modes (M34): appended as one block.
mod failure_modes_summary;
mod failure_taxonomies;
#[cfg(test)]
mod tests_failure_modes;
#[cfg(test)]
mod tests_trace_counts;
#[cfg(test)]
mod tests_trace_evidence;
#[cfg(test)]
mod tests_trace_tags;
mod trace_tags;

// Track residue (M32): appended as one block, per docs/design/README.md.
mod benchmarks_case_stats;
mod outcome_policies;
mod outcome_trust;
mod outcomes;
mod outcomes_coverage;
mod outcomes_derive;
mod outcomes_survey;
#[cfg(test)]
mod tests_agent_targets;
#[cfg(test)]
mod tests_case_stats;
#[cfg(test)]
mod tests_lab_fixture;
#[cfg(test)]
mod tests_mined_cases;
#[cfg(test)]
mod tests_operate;
#[cfg(test)]
mod tests_outcomes;
#[cfg(test)]
mod tests_outcomes_derive;
#[cfg(test)]
mod tests_outcomes_lab;
#[cfg(test)]
mod tests_outcomes_policy;
#[cfg(test)]
mod tests_targeted_run;
#[cfg(test)]
mod tests_traffic_replays;
#[cfg(test)]
mod tests_traffic_replays_queue;
mod traffic_replays;
mod traffic_replays_start;

use std::sync::{Arc, RwLock};

use axum::{
    extract::DefaultBodyLimit,
    routing::{delete, get, post, put},
    Router,
};

use lighttrack_core::PriceBook;
use lighttrack_store::{SqliteStore, Store};

use auth::AuthMode;
use state::AppState;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // First, before anything can want to say something: every diagnostic below this line is a
    // structured event on stdout (see `logging`).
    logging::init();

    let bind = env_or("LIGHTTRACK_BIND", "127.0.0.1:8787");
    let db = env_or("LIGHTTRACK_DB", "data/lighttrack.db");
    let pricing = env_or("LIGHTTRACK_PRICING", "config/pricing.json");
    let auth_mode = AuthMode::from_env(&env_or("LIGHTTRACK_AUTH_MODE", "dev"));
    let admin_key = std::env::var("LIGHTTRACK_ADMIN_KEY")
        .ok()
        .filter(|s| !s.is_empty());
    // Before the store is opened, the router is built or a port is bound: an instance that
    // authenticates nobody does not start unless someone said the sentence (see
    // `credential_boundary`). This is the one decision that cannot be a per-request check — a guard
    // raising inside a handler leaves the process up, the port open and the health check green.
    let boot = credential_boundary::check_boot(
        auth_mode,
        admin_key.as_deref(),
        std::env::var(credential_boundary::OPT_OUT_ENV)
            .ok()
            .as_deref(),
        loopback::is_loopback_bind(&bind),
    )?;

    let relay_device_key = std::env::var("LIGHTTRACK_RELAY_DEVICE_KEY")
        .ok()
        .filter(|s| !s.is_empty());
    let relay_flat_cost = state::env_parsed("LIGHTTRACK_RELAY_FLAT_COST_USD", 1.0_f64);

    // Backend selection (store_select): postgres:// → Postgres, firestore… → Firestore, sqlite://<path>
    // or unset → SQLite; any other scheme refuses to boot rather than silently opening LIGHTTRACK_DB.
    let target = store_select::select(
        std::env::var("LIGHTTRACK_DATABASE_URL").ok().as_deref(),
        &db,
    )
    .map_err(anyhow::Error::msg)?;
    let backend = target.backend();

    // The Postgres store calls `block_on` internally, which panics if run on the async main thread.
    // Do the connect + seeding on a blocking thread; the request handlers already use spawn_blocking.
    type StartupState = (
        Arc<dyn Store + Send + Sync>,
        PriceBook,
        lighttrack_core::PriceBookPosture,
        std::collections::HashMap<String, state::ProjectPolicy>,
    );
    let (store, book, price_posture, project_policies) = tokio::task::spawn_blocking(
        move || -> anyhow::Result<StartupState> {
            let store: Arc<dyn Store + Send + Sync> = match &target {
                store_select::StoreTarget::Postgres(url) => {
                    Arc::new(lighttrack_store_pg::PgStore::connect(url)?)
                }
                store_select::StoreTarget::Firestore(url) => {
                    Arc::new(lighttrack_store_firestore::FirestoreStore::connect(url)?)
                }
                store_select::StoreTarget::Sqlite(path) => Arc::new(SqliteStore::open(path)?),
            };

            // Seed the price book from pricing.json on first run; thereafter the DB is the source of truth.
            // "First run" is read as "the book is empty", so the seed is written as one unit: a seed
            // that stopped halfway must leave the book empty, or no later start would finish it.
            if store.list_prices()?.is_empty() {
                let (seed, from) = crate::prices::seed_book(&pricing);
                store.seed_prices(&seed.rows())?;
                let source = match from {
                    crate::prices::PriceSeed::File => pricing.clone(),
                    crate::prices::PriceSeed::Embedded => "compiled-in default".to_string(),
                };
                tracing::info!(count = seed.len(), source = %source, "seeded model prices into the DB");
            }
            let price_rows = store.list_prices()?;
            let price_posture = crate::prices::measure_posture(&price_rows);
            let book = PriceBook::from_rows(&price_rows).with_aliases(crate::prices::declared_aliases());
            // Warm the per-project persistence-policy cache here too: this closure is the one
            // startup context allowed to call the store synchronously (Postgres `block_on`s
            // internally and panics on the async main thread — created-after-startup projects
            // are added on create / first sight).
            let project_policies: std::collections::HashMap<_, _> = store
                .list_projects()
                .unwrap_or_default()
                .into_iter()
                .map(|p| (p.id.clone(), state::ProjectPolicy::from(&p)))
                .collect();
            Ok((store, book, price_posture, project_policies))
        },
    )
    .await??;
    let n_prices = book.len();

    let alerts = Arc::new(alerts::Alerter::from_env());
    // The ledger, the routing table and breach attribution all hang off this. Attribution used to
    // open a SECOND SQLite handle from a path re-derived from env, which meant it was simply absent
    // on Postgres and Firestore — the backends carrying production traffic.
    alerts.attach_store(store.clone());
    let alerts_desc = alerts.describe();
    let rejection_flush = alerts::flush::interval();
    let rejection_flush_desc = alerts::flush::describe();
    let redact = Arc::new(redact::Redactor::from_env());
    let redact_desc = redact.describe();
    let billing = Arc::new(lighttrack_billing::BillingRegistry::from_env());
    let billing_desc = billing.describe();
    let collective = Arc::new(collective::Collective::from_env());
    let collective_desc = collective.describe();
    collective.warn_if_hub_is_weak(auth_mode);
    let seen_webhooks = Arc::new(idempotency::SeenWebhooks::new(
        idempotency::DEFAULT_CAPACITY,
    ));
    let rejections = Arc::new(rejections::RejectionLedger::new());
    let ingest_guard = Arc::new(shed::IngestGuard::from_env());
    let shed_desc = ingest_guard.describe();
    let auth_throttle = Arc::new(auth_throttle::AuthThrottle::from_env());
    let auth_throttle_desc = auth_throttle.describe();
    let maintenance_cfg = storage::SweepConfig::from_env();
    let maintenance_desc = storage::describe(maintenance_cfg);
    let state = AppState {
        store,
        prices: Arc::new(RwLock::new(book)),
        auth_mode,
        admin_key,
        relay_device_key,
        relay_flat_cost,
        alerts,
        redact,
        billing,
        collective,
        seen_webhooks,
        rejections,
        ingest_guard,
        auth_throttle,
        project_policies: Arc::new(state::ProjectPolicyCache::new(project_policies)),
        activity: Arc::new(storage::ActivityGauge::default()),
        maintenance: Arc::new(storage::Maintenance::default()),
        maintenance_desc: maintenance_desc.clone(),
        policy_cooldowns: Default::default(),
        boot,
        outcome_trust: outcome_trust::OutcomeTrustMode::from_env(),
    };

    let sweep = forecast_sweep::SweepConfig::from_env();
    let sweep_desc = forecast_sweep::describe(sweep);
    let sched_sweep = schedule_sweep::SweepConfig::from_env();
    let sched_sweep_desc = schedule_sweep::describe(sched_sweep);
    let auto_contribute_desc =
        collective_auto::AutoContribute::describe(&collective_auto::AutoContribute::from_env());
    let canary_sweep = prompt_canary_sweep::SweepConfig::from_env();
    let canary_sweep_desc = prompt_canary_sweep::describe(canary_sweep);
    // Bind before anything says "listening" and before any background task starts: the bind is the
    // last step that can refuse this process (a port already held), and an instance that cannot
    // serve must neither announce that it is serving nor leave sweeps running on its store. The
    // address logged is the one the socket actually holds, so `:0` reports the port it was given.
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    let bound = listener.local_addr()?;
    // The whole runtime configuration as one indexed event: "why did prod behave differently" is a
    // field comparison across two boots, not a diff of two prose lines. The human-critical part (are
    // we up, and on what address) stays in the message so it reads at a glance in either format.
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        store = backend,
        priced_models = n_prices,
        auth = ?state.auth_mode,
        admin_key = if state.admin_key.is_some() { "set" } else { "unset" },
        auth_throttle = %auth_throttle_desc,
        alerts = %alerts_desc,
        alert_rejection_flush = %rejection_flush_desc,
        forecast_sweep = %sweep_desc,
        schedule_sweep = %sched_sweep_desc,
        prompt_canary_sweep = %canary_sweep_desc,
        ingest = %shed_desc,
        maintenance = %maintenance_desc,
        redact = %redact_desc,
        billing = %billing_desc,
        collective = %collective_desc,
        collective_auto_contribute = %auto_contribute_desc,
        "lighttrack-api v{} listening on http://{bound}",
        env!("CARGO_PKG_VERSION"),
    );
    // Redaction is a *storage* posture: what an operator believes is in the DB has to match what is
    // actually in it, and the default changed (D14). Its own line, at a level that matches the risk.
    state.redact.log_posture();
    // Same discipline, for the same reason: every cost, margin, limit and forecast number is
    // computed from the price book, so an unverified book is a posture an operator must be told
    // about at boot rather than discover from a number that felt wrong.
    prices::log_price_posture(&price_posture);
    // What this backend can and cannot serve, named once at boot. Until the manifest existed the
    // only record of a gap was a 501 someone hit in production.
    capabilities::log_posture(&state.store.capabilities());
    // `auth=Dev` in the banner above is one field among many; an unauthenticated server deserves a
    // block you cannot skim past, so that one stays a raw multi-line stderr shout rather than
    // becoming a JSON string with `\n`s in it.
    auth::warn_if_unenforced(state.auth_mode, state.admin_key.is_some());
    relay_devices::warn_if_legacy_key(state.relay_device_key.is_some());

    // Pre-emptive forecast alerts on a timer (off unless configured). Detached: it never shares a
    // task with a request, and its store reads go to the blocking pool like any handler's.
    forecast_sweep::spawn(state.clone(), sweep);

    // Stored schedules, and the relay's dead-letter reap. On by default: a schedule an operator
    // wrote down and that never fires is a broken feature, not a respected default. It is also the
    // only thing that reaps a vanished device's tasks when nothing is polling for a lease.
    schedule_sweep::spawn(state.clone(), sched_sweep);

    // The served-version quality loop (M23): compare each prompt's canary label against production
    // and, only where a prompt opted in, move the label back. Off unless configured — a background
    // task that can change what a deployment serves is not something an upgrade turns on.
    prompt_canary_sweep::spawn(state.clone(), canary_sweep);

    // Flush the in-process rejection ledger into `ingest_rejected` alert rows. The counter itself
    // stays in RAM (a store write per rejected call would be on the ingest path); its deltas become
    // durable here, so "the caps turned 4,000 calls away last night" survives a restart.
    alerts::flush::spawn(state.clone(), rejection_flush);

    // Quiet-window store maintenance: checkpoint the journal and hand already-freed pages back to
    // the filesystem, gated on the activity gauge. Lossless — it never deletes a row — and every
    // pass, including every deferral, lands in the flight recorder behind /v1/storage/status.
    storage::spawn(state.clone(), maintenance_cfg);

    // The web viewer sits outside `build_router`'s contract access layer (its routes are pages,
    // not declared `/v1` operations) but inside the loopback Host guard below, like every route.
    let app = build_router(state.clone()).merge(ui::router(state));
    let app = if boot == credential_boundary::Boot::LoopbackOnly {
        tracing::warn!(bind = %bind, "unauthenticated on loopback: serving loopback Host names only");
        app.layer(axum::middleware::from_fn(loopback::require_loopback_host))
    } else {
        app
    };

    // `into_make_service_with_connect_info` is what puts the socket peer address in each request's
    // extensions. Without it there is no source identity and `auth_throttle` silently does nothing —
    // so this is not an optional nicety, it is the throttle's input.
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await?;
    Ok(())
}

pub(crate) fn build_router(state: AppState) -> Router {
    let body_limit = events_validate::body_limit_bytes();
    let batch_body_limit = events_validate::batch_body_limit_bytes();
    // Load shedding is layered onto the ingest POST *methods* only: a bounded write path is what
    // keeps the server responsive under overload, while the operator's own reads (including
    // `/v1/ingest/status`, the surface that says whether we ARE shedding) stay answerable.
    let shed_ingest = axum::middleware::from_fn_with_state(state.clone(), shed::ingest_admission);
    Router::new()
        // One process, two answers, plus the rollup. `/health/live` answers "is this process
        // wedged?" and touches nothing outside the process; `/health/ready` answers "should
        // traffic arrive?" and observes the real store. Pointing a restarter at the second turns a
        // slow dependency into a restart loop; pointing a router at the first sends traffic to a
        // pod that is up and cannot serve. `/health` stays the operator rollup — see `health`.
        .route("/health", get(health::composite))
        .route("/health/live", get(health::live))
        .route("/health/ready", get(health::ready))
        // Unauthenticated like /health: it describes the API's shape, never anyone's data.
        .route("/openapi.json", get(openapi::get_openapi))
        .route("/v1/capabilities", get(capabilities::get_capabilities))
        .route(
            "/v1/events",
            post(events::post_event)
                .layer(shed_ingest.clone())
                .get(events_query::get_events)
                .layer(DefaultBodyLimit::max(body_limit)),
        )
        .route(
            "/v1/events/batch",
            post(events_batch::post_batch)
                .layer(DefaultBodyLimit::max(batch_body_limit))
                .layer(shed_ingest.clone()),
        )
        .route("/v1/ingest/status", get(shed::get_ingest_status))
        .route("/v1/storage/status", get(storage::get_storage_status))
        .route("/v1/events/{id}", get(events_query::get_event_by_id))
        .route(
            "/v1/traces",
            // The OTLP door is an ingest door: one export fans a whole batch into the same write
            // path, so it takes a shed permit exactly like `/v1/events/batch`. Same ordering trick
            // as the routes above — the layer wraps only the methods added before it, so the GET
            // added afterwards stays unguarded: an operator's reads must answer while we shed.
            post(otlp::post_traces)
                .layer(shed_ingest)
                .get(traces::list_traces)
                .layer(DefaultBodyLimit::max(batch_body_limit)),
        )
        .route("/v1/traces/{id}", get(traces::get_trace))
        .route("/v1/tool-calls", get(tool_calls::list_tool_calls))
        .route("/v1/tool-calls/stats", get(tool_calls::tool_call_stats))
        .route("/v1/traces/{id}/score", post(traces_score::score_trace))
        .route("/v1/costs", get(events_query::get_costs))
        .route("/v1/costs/prompts", get(events_query::get_prompt_costs))
        .route("/v1/costs/unpriced", get(costs_unpriced::get_unpriced))
        // The quality half of `/v1/costs/prompts`: how good each served version actually is.
        .route("/v1/quality/prompts", get(quality::get_prompt_quality))
        .route("/v1/usecases", get(events_query::get_usecases))
        .route("/v1/rollup", get(rollup::get_rollup))
        .route(
            "/v1/scores",
            post(scores::post_score).get(scores::get_scores),
        )
        .route("/v1/prices", get(prices::get_prices))
        .route(
            "/v1/prices/history/{provider}/{model}",
            get(prices::get_price_history),
        )
        .route("/v1/prices/{provider}/{model}", put(prices_fill::put_price))
        .route(
            "/v1/projects/{id}/datasets",
            post(datasets::create_dataset).get(datasets::list_datasets),
        )
        .route("/v1/datasets/{id}", get(datasets::get_dataset))
        .route(
            "/v1/datasets/{id}/items",
            post(datasets::add_dataset_item).get(datasets::list_dataset_items),
        )
        .route("/v1/datasets/{id}/freeze", post(datasets::freeze_dataset))
        // "Promote to golden set": a labelled production event becomes a permanent eval case with
        // its human verdict copied across, instead of the grade evaporating in a spreadsheet.
        .route(
            "/v1/datasets/{id}/items/from-label",
            post(labels_promote::item_from_label),
        )
        .route(
            "/v1/datasets/{id}/labels",
            get(labels_promote::dataset_labels),
        )
        // Eval corpus lineage (M24): a frozen set is a checkpoint, not a dead end.
        .route(
            "/v1/datasets/{id}/fork",
            post(datasets_lineage::fork_dataset),
        )
        .route(
            "/v1/datasets/{id}/items/import",
            post(datasets_lineage::import_dataset_items),
        )
        .route(
            "/v1/projects/{id}/datasets/versions",
            get(datasets_lineage::list_dataset_versions),
        )
        .route(
            "/v1/labels",
            post(labels::create_label).get(labels::list_labels),
        )
        // Label sessions: a server-owned queue of a comparison's cells, answered by one person.
        .route(
            "/v1/label-sessions",
            post(label_sessions::create_session).get(label_sessions::list_sessions),
        )
        .route("/v1/label-sessions/{id}", get(label_sessions::get_session))
        .route(
            "/v1/label-sessions/{id}/next",
            get(label_sessions::next_item),
        )
        .route(
            "/v1/label-sessions/{id}/finish",
            post(label_sessions::finish_session),
        )
        .route("/v1/label-splits", post(judge_forge::create_split))
        .route("/v1/label-splits/{id}", get(judge_forge::get_split))
        .route(
            "/v1/label-splits/{id}/unseal",
            post(judge_forge::unseal_split),
        )
        .route(
            "/v1/label-splits/{id}/accept",
            post(judge_forge_accept::accept_split),
        )
        .route(
            "/v1/label-splits/{id}/items",
            get(judge_forge_model::list_items),
        )
        .route(
            "/v1/judge-trials",
            post(judge_forge_trials::create_trials).get(judge_forge_trials::list_trials),
        )
        .route(
            "/v1/calibrations",
            post(labels::create_calibration).get(labels::list_calibrations),
        )
        .route(
            "/v1/calibrations/compute",
            post(calibrations_compute::compute_calibration),
        )
        .route("/v1/judges/trust", get(judges::judge_trust))
        .route(
            "/v1/projects/{id}/rubrics",
            post(rubrics::create_rubric).get(rubrics::list_rubrics),
        )
        // The use-case registry: what this project SAYS it uses an LLM for. `coverage` is declared
        // before `{key}` so the literal path segment is not swallowed by the parameter.
        .route(
            "/v1/projects/{id}/use-cases",
            post(use_cases::upsert_use_case).get(use_cases::list_use_cases),
        )
        .route(
            "/v1/projects/{id}/use-cases/coverage",
            get(use_cases::coverage),
        )
        .route(
            "/v1/projects/{id}/use-cases/{key}",
            get(use_cases::get_use_case).delete(use_cases::delete_use_case),
        )
        .route(
            "/v1/projects/{id}/use-cases/{key}/benchmarks",
            get(use_case_evidence::list_covering_benchmarks),
        )
        .route("/v1/rubrics/{id}", get(rubrics::get_rubric))
        .route(
            "/v1/rubrics/{id}/versions",
            post(rubrics::create_rubric_version),
        )
        .route(
            "/v1/projects/{id}/benchmarks",
            post(benchmarks::create_benchmark).get(benchmarks::list_benchmarks),
        )
        .route("/v1/benchmarks/{id}", get(benchmarks::get_benchmark))
        .route(
            "/v1/benchmarks/{id}/runs",
            get(benchmarks::list_benchmark_runs),
        )
        .route("/v1/benchmarks/{id}/gate", get(benchmarks::benchmark_gate))
        .route(
            "/v1/benchmarks/{id}/regression",
            get(benchmarks_regression::benchmark_regression),
        )
        .route(
            "/v1/benchmarks/{id}/corrected",
            get(benchmarks_corrected::benchmark_corrected),
        )
        .route("/v1/benchmark-runs", post(benchmarks::post_benchmark_run))
        .route(
            "/v1/benchmarks/{id}/matrices",
            post(benchmark_matrices::post_benchmark_matrix)
                .get(benchmark_matrices::list_benchmark_matrices),
        )
        .route(
            "/v1/benchmarks/{id}/matrices/{matrix_id}",
            get(benchmark_matrices::get_benchmark_matrix),
        )
        .route(
            "/v1/benchmarks/{id}/enqueue",
            post(jobs_enqueue::enqueue_benchmark),
        )
        .route(
            "/v1/projects/{id}/prompts",
            post(prompts::create_prompt).get(prompts::list_prompts),
        )
        .route(
            "/v1/projects/{id}/prompts/{name}",
            get(prompts::get_prompt).put(prompts::link_benchmark),
        )
        .route(
            "/v1/projects/{id}/prompts/{name}/versions",
            post(prompts::add_version).get(prompts::list_versions),
        )
        .route(
            "/v1/projects/{id}/prompts/{name}/canary",
            axum::routing::put(prompts_canary::set_canary),
        )
        .route(
            "/v1/projects/{id}/prompts/{name}/promote",
            post(prompts::promote),
        )
        .route(
            "/v1/jobs",
            get(jobs::list_jobs).post(jobs_enqueue::enqueue_job),
        )
        .route("/v1/jobs/claim", post(jobs::claim_job))
        .route("/v1/jobs/{id}", get(jobs::get_job))
        .route("/v1/jobs/{id}/cancel", post(jobs::cancel_job))
        .route("/v1/jobs/{id}/progress", post(jobs::job_progress))
        .route("/v1/jobs/{id}/renew", post(jobs::job_renew))
        .route("/v1/jobs/{id}/finish", post(jobs::job_finish))
        .route(
            "/v1/projects/{id}/schedules",
            post(schedules::create_schedule).get(schedules::list_schedules),
        )
        .route("/v1/schedules", get(schedules::list_all_schedules))
        .route(
            "/v1/schedules/{id}",
            put(schedules::update_schedule).delete(schedules::delete_schedule),
        )
        .route("/v1/schedules/{id}/runs", get(schedules::schedule_runs))
        .route(
            "/v1/projects",
            post(projects::create_project).get(projects::list_projects),
        )
        .route(
            "/v1/projects/{id}",
            put(projects::update_project).delete(projects::archive_project),
        )
        .route(
            "/v1/projects/{id}/redaction",
            get(redaction::get_redaction_posture),
        )
        .route(
            "/v1/projects/{id}/keys",
            post(projects_keys::create_key).get(projects_keys::list_keys),
        )
        .route(
            "/v1/projects/{id}/keys/{kid}",
            delete(projects_keys::revoke_key),
        )
        .route(
            "/v1/projects/{id}/keys/{kid}/rotate",
            post(projects_keys::rotate_key),
        )
        .route(
            "/v1/projects/{id}/limits",
            post(limits::create_limit).get(limits::list_limits),
        )
        .route(
            "/v1/limits/{id}",
            put(limits::update_limit).delete(limits::delete_limit),
        )
        .route(
            "/v1/projects/{id}/margin-policies",
            post(margin_policies::create_policy).get(margin_policies::list_policies),
        )
        .route(
            "/v1/projects/{id}/margin-policies/{pid}",
            delete(margin_policies::delete_policy),
        )
        .route("/v1/limits/status", get(limits::limits_status))
        .route("/v1/limits/usage", get(limits_usage::usage_by_scope))
        .route("/v1/limits/preview", get(limits_preview::preview_limit))
        .route(
            "/v1/relay/tasks",
            post(relay::enqueue_task).get(relay::list_tasks),
        )
        .route("/v1/relay/tasks/{id}", get(relay::get_task))
        .route(
            "/v1/relay/tasks/{id}/result",
            post(relay_result::post_result),
        )
        .route("/v1/relay/tasks/{id}/renew", post(relay_lease::renew_lease))
        .route(
            "/v1/relay/tasks/{id}/progress",
            post(relay_lease::post_progress),
        )
        .route(
            "/v1/relay/tasks/{id}/cancel",
            post(relay_lease::cancel_task),
        )
        .route("/v1/relay/lease", post(relay_lease::lease_tasks))
        .route(
            "/v1/relay/devices",
            post(relay_devices::create_device).get(relay_devices::list_devices),
        )
        .route(
            "/v1/relay/devices/{id}",
            delete(relay_devices::revoke_device),
        )
        .route("/v1/relay/actions", get(relay_actions::list_actions))
        .route(
            "/v1/relay/actions/{action_type}/dataset",
            post(relay_actions::snapshot_dataset),
        )
        .route("/v1/revenue", post(revenue::post_revenue))
        .route("/v1/revenue/reprice", post(revenue_reprice::post_reprice))
        .route("/v1/margin", get(revenue::get_margin))
        .route("/v1/margin/trend", get(revenue::get_margin_trend))
        .route(
            "/v1/margin/customer/{id}",
            get(revenue::get_customer_margin),
        )
        .route("/v1/margin/simulate", get(revenue::get_margin_simulate))
        .route("/v1/forecast", get(forecast::get_forecast))
        .route(
            "/v1/billing/{provider}/webhook",
            post(billing::post_webhook),
        )
        .route("/v1/collective/digest", get(collective::get_digest))
        .route("/v1/collective/ingest", post(collective::post_ingest))
        .route(
            "/v1/collective/leaderboard",
            get(collective::get_leaderboard),
        )
        .route(
            "/v1/collective/contribution",
            delete(collective::delete_contribution),
        )
        // The contributor side: push our digest to a hub and record what it said, then read the
        // record back.
        .route(
            "/v1/collective/contribute",
            post(collective::post_contribute),
        )
        .route(
            "/v1/collective/contributions",
            get(collective::get_contributions),
        )
        // The alert ledger: what fired, who was told, who acknowledged it, and what came of it.
        .route("/v1/alerts", get(alerts::read::list_alerts))
        .route("/v1/alerts/{id}/ack", post(alerts::read::ack_alert))
        .route(
            "/v1/alerts/{id}/resolution",
            post(alerts::read::attach_resolution),
        )
        .route(
            "/v1/projects/{id}/alert-channels",
            get(alerts::routing::list_channels).put(alerts::routing::put_channel),
        )
        .route(
            "/v1/projects/{id}/alert-channels/{cid}",
            delete(alerts::routing::delete_channel),
        )
        .route(
            "/v1/alert-channels/{id}/test",
            post(alerts::routing::test_channel),
        )
        .route(
            "/v1/alert-channels/{id}/rotate-secret",
            post(alerts::rotation::rotate_secret),
        )
        // Track residue (M32): appended as one block.
        .route(
            "/v1/outcomes",
            post(outcomes::create_outcome).get(outcomes::list_outcomes),
        )
        .route("/v1/outcomes/coverage", get(outcomes_coverage::coverage))
        .route(
            "/v1/projects/{id}/outcome-policies",
            get(outcome_policies::list_policies),
        )
        .route(
            "/v1/projects/{id}/outcome-policies/{name}",
            put(outcome_policies::put_policy),
        )
        .route(
            "/v1/projects/{id}/outcome-policies/{name}/derive",
            post(outcomes_derive::derive_labels),
        )
        .route(
            "/v1/benchmarks/{id}/case-stats",
            get(benchmarks_case_stats::benchmark_case_stats),
        )
        .route(
            "/v1/replays",
            post(traffic_replays_start::start_replay).get(traffic_replays::list_replays),
        )
        .route("/v1/replays/{id}", get(traffic_replays::get_replay))
        // Failure modes (M34): appended as one block.
        .route(
            "/v1/failure-taxonomies",
            post(failure_taxonomies::create_taxonomy).get(failure_taxonomies::list_taxonomies),
        )
        .route(
            "/v1/failure-taxonomies/{id}",
            get(failure_taxonomies::get_taxonomy).put(failure_taxonomies::update_taxonomy),
        )
        .route(
            "/v1/failure-taxonomies/{id}/freeze",
            post(failure_taxonomies::freeze_taxonomy),
        )
        .route(
            "/v1/trace-screens",
            post(trace_tags::create_screens).get(trace_tags::list_screens),
        )
        .route(
            "/v1/trace-annotations",
            post(trace_tags::create_annotations).get(trace_tags::list_annotations),
        )
        .route(
            "/v1/failure-modes/summary",
            get(failure_modes_summary::summary),
        )
        // Innermost of the three router-wide layers: the contract's `access` column, enforced.
        // It resolves (method, MatchedPath) to one `Endpoint` row and applies the declared rule
        // BEFORE any extractor runs, which is what lets an unauthenticated POST be told 401 rather
        // than learning the body schema from a 422 first. All logic lives in `access_layer`.
        //
        // It sits inside `source_scope` (which `guards::authenticate` reads) and therefore outside
        // the per-route ingest shed, so an ingest POST now authenticates before it takes a shed
        // permit. Deliberate: `Router::layer` cannot be placed inside a `MethodRouter`'s own
        // layers, and the failed-credential throttle already bounds the keyless case.
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            access_layer::enforce,
        ))
        // Over every route: the maintenance sweep's activity gauge. It must see ALL foreground work,
        // not just the ingest doors — a long analytical read holds a WAL snapshot and is exactly the
        // work a checkpoint should not compete with — so it is layered here rather than beside the
        // ingest shed. The token decrements on drop, so a panicking or cancelled handler cannot
        // leave the gauge permanently busy and silently switch maintenance off forever.
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            storage::track_activity,
        ))
        // Outermost, over every route: it only establishes the failed-auth throttle's view of *who*
        // is calling (the socket peer), which `guards::authenticate` then reads. Routes that never
        // authenticate — `/health`, the HMAC-signed billing webhook — are unaffected by it.
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth_throttle::source_scope,
        ))
        // Outside everything: extractor rejections (plain text) leave in the API error envelope.
        .layer(axum::middleware::map_response(
            json_envelope::envelope_rejections,
        ))
        .with_state(state)
}

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_string())
}
