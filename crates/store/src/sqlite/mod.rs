//! SQLite-backed [`Store`] — the local-development backend (bundled SQLite, no external service).
//!
//! `SqliteStore` delegates every method to a per-domain submodule of free functions over a
//! `&Connection` — one per surface, thirty-odd of them today, declared below in the order the
//! `impl Store` block visits them. The timestamp/enum/JSON codecs are shared across all backends —
//! see [`crate::codec`].
//!
//! **Concurrency.** Writes serialize behind one mutex-guarded connection; reads are served from a
//! pool of read-only connections ([`pool`]) that, under WAL, take a consistent snapshot without
//! blocking or being blocked by ingest. See [`SqliteStore::read`] vs [`SqliteStore::with`].

mod alert_channels;
mod alerts;
mod benchmark_matrices;
mod benchmarks;
mod calibrations;
mod collective;
mod contributions;
mod dataset_fork;
mod dataset_import;
mod datasets;
mod devices;
mod events;
mod forecast;
mod jobs;
mod judge_forge;
mod label_sessions;
mod labels;
mod limits;
mod maintenance;
mod margin_policies;
mod metrics;
mod pool;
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
mod schema;
mod score_summary;
mod scores;
mod tool_calls;
mod unscored;
mod usage_cache;
mod use_case_evidence;
mod use_cases;
// Track residue (M32): appended as one block.
mod outcome_policies;
mod outcomes;
// Failure modes (M34): appended as one block.
mod failure_taxonomies;
mod trace_annotations;
mod trace_screens;

#[cfg(test)]
mod bench;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_collective;
#[cfg(test)]
mod tests_concurrency;
#[cfg(test)]
mod tests_maintenance;
#[cfg(test)]
mod tests_metrics;
#[cfg(test)]
mod tests_migration;

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use lighttrack_core::time::Timestamp;
use rusqlite::Connection;
use serde_json::Value;

use lighttrack_core::{
    Alert, AlertChannel, ApiKey, Benchmark, BenchmarkMatrix, BenchmarkRun, CalibrationRecord,
    CollectiveEntry, ContributionRecord, CostByDimension, Dataset, DatasetItem, Delivery, Device,
    DeviceEligibility, Dimension, Job, JobCancel, JobFinish, JobProgress, Label, LabelFilter,
    LeaseHeld, LimitRule, LimitScope, LlmEvent, ModelPriceRow, Project, Prompt, PromptVersion,
    RelayCancel, RelayOutcome, RelaySettle, RelayTask, RevenueEvent, RollupQuery, RollupRow,
    Rubric, Schedule, Score, TokensByDimension, TraceSummary, UseCase,
};

use crate::{
    capabilities::{Capabilities, Surface},
    Admission, AlertAdmission, AlertFilter, CollectiveFilter, CostRow, CustomerCostRow,
    DailyDimCost, DailyUsage, DbMetricsReport, EventFilter, EventPage, MaintenancePass,
    MaintenanceRequest, RedactionPostureRow, ReplaceAck, RepriceReport, Result, Scope, ScopeUsage,
    ScoreFilter, ScoreSummaryRow, StorageReport, Store, StoreError, TraceEvents, TraceFilter,
    TracePage, Usage, UseCaseCostRow,
};

use metrics::DbOp;

/// The tenant filter for a read that already seeks by its own key: `AND (?n IS NULL OR
/// project_id = ?n)`, appended to the `WHERE` clause.
///
/// The `OR` form [`project_pred`] avoids is right here and wrong there. These statements seek on a
/// primary key (or a parent key), so there is no index for the planner to lose, and keeping ONE
/// statement shape across both scopes keeps the prepared-statement cache warm — the alternative
/// (two texts, chosen per call) doubles every point read's cache entry.
///
/// `NULL` — an operator scope — matches every row including the project-less ones; a project scope
/// matches only its own, and never a `NULL`-project row.
pub(super) fn scope_and(slot: usize) -> String {
    format!(" AND (?{slot} IS NULL OR project_id = ?{slot})")
}

/// A **sargable** project predicate for `?1`-bound project queries. When a project is given this is an
/// index-seekable equality (`project_id = ?1`), so a `WHERE project_pred(..) AND ts >= ?2 AND ts < ?3`
/// rides `idx_events_project_ts`; when it is absent it is a constant TRUE (the all-projects path is
/// inherently a scan). This replaces the `(?1 IS NULL OR project_id = ?1)` form, which the SQLite
/// planner cannot use the index for **even when a project IS given** — the `OR` with a non-column
/// condition forces a full table scan of `events` (across all projects and all time) under the global
/// connection mutex on every windowed cost/usage/forecast read. The `?1` binding is unchanged in both
/// arms, so callers bind exactly as before.
pub(super) fn project_pred(project: Option<&str>) -> &'static str {
    if project.is_some() {
        "project_id = ?1"
    } else {
        "?1 IS NULL"
    }
}

/// How a store is opened. Only [`SqliteStore::open`]'s defaults ship; the knobs exist so tests and
/// the throughput harness can construct the pre-WAL, single-connection store for comparison.
pub(crate) struct OpenOpts {
    /// Request WAL journalling. Ignored (and impossible) for in-memory databases.
    pub(crate) wal: bool,
    /// Read-only connections to pre-open. `0` routes reads back through the write connection.
    pub(crate) read_pool: usize,
}

impl Default for OpenOpts {
    fn default() -> Self {
        Self {
            wal: true,
            read_pool: pool::configured_size(),
        }
    }
}

/// SQLite store: one serialized write connection plus a pool of read-only connections.
pub struct SqliteStore {
    /// The **write** connection. Every mutation — and every admission decision — serializes here,
    /// so the check-then-insert critical section is exactly as atomic as it was when this mutex
    /// guarded reads too.
    conn: Mutex<Connection>,
    /// Read-only connections, used by every side-effect-free `Store` method. Empty when WAL is
    /// unavailable or an in-memory database is in play, in which case reads fall back to `conn`.
    readers: pool::ReadPool,
    /// Incremental rolling-usage totals for admission control, so a cap check costs `O(new events)`
    /// instead of re-aggregating the whole window. Locked *before* `conn` in the two admission
    /// methods, so the count-then-insert stays one atomic critical section. See [`usage_cache`].
    usage_cache: Mutex<usage_cache::UsageCache>,
    /// The database file, kept so the storage report can stat the WAL sidecar and name the file it
    /// is accounting for. `None` for an in-memory store — which has no file, and must not be given
    /// a plausible-looking path in a report an operator reads about disk.
    path: Option<PathBuf>,
    /// The store's own instrumentation — in-memory rings keyed by operation family. Never a table:
    /// an instrument that wrote to the database would double every measured operation and contend
    /// for the locks it is measuring. See [`metrics`].
    meter: metrics::Meter,
}

impl SqliteStore {
    /// Open (creating parent dirs and the file if needed) and ensure the schema exists.
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        Self::open_with(path, OpenOpts::default())
    }

    pub(crate) fn open_with<P: AsRef<Path>>(path: P, opts: OpenOpts) -> Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(pool::BUSY_TIMEOUT)?;
        // Migrate on the write connection *before* opening readers: a read-only connection can't
        // apply an ALTER, and pooled readers must never observe a pre-migration schema.
        schema::apply(&conn)?;
        // After the schema batch, which requests WAL itself but swallows the answer — journal mode is
        // a property of the file, so an existing pre-WAL database is upgraded here on open.
        let wal = set_journal_mode(&conn, opts.wal)?;
        // A pool without WAL would be a pessimisation, not an optimisation: under the rollback
        // journal a reader's SHARED lock blocks the writer outright. Fall back to the pre-pool
        // behavior (all calls through the write connection) and say so.
        let readers = if wal && opts.read_pool > 0 {
            pool::ReadPool::open(path, opts.read_pool)?
        } else {
            if opts.wal && !wal {
                eprintln!(
                    "lighttrack-store: WAL journalling unavailable for {} — reads will serialize \
                     behind writes (is the database on a network filesystem?)",
                    path.display()
                );
            }
            pool::ReadPool::disabled()
        };
        Ok(Self {
            conn: Mutex::new(conn),
            readers,
            usage_cache: Mutex::new(usage_cache::UsageCache::default()),
            path: Some(path.to_path_buf()),
            meter: metrics::Meter::default(),
        })
    }

    /// In-memory store, for tests. A `:memory:` database is private to its connection, so there is
    /// no read pool (and no WAL) — every call goes through the single connection, as before.
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        schema::apply(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            readers: pool::ReadPool::disabled(),
            usage_cache: Mutex::new(usage_cache::UsageCache::default()),
            path: None,
            meter: metrics::Meter::default(),
        })
    }

    /// Run a closure with the locked **write** connection. Anything that mutates goes through here.
    ///
    /// Unkeyed — the operation is attributed to `other.write`. Prefer [`Self::with_op`] with the
    /// family the call belongs to; this exists so that no operation is ever *invisible*, which is a
    /// blind spot that reads as silence.
    fn with<R>(&self, f: impl FnOnce(&Connection) -> R) -> R {
        self.with_op(DbOp::OtherWrite, f)
    }

    /// [`Self::with`], attributed to a named operation family.
    ///
    /// The wait for the write connection is recorded under its OWN key and excluded from the
    /// operation's time: waiting behind another writer and being slow yourself have disjoint
    /// remedies, and folding them together indicts the wrong one.
    fn with_op<R>(&self, op: DbOp, f: impl FnOnce(&Connection) -> R) -> R {
        let queued = Instant::now();
        // A poisoned lock means one earlier closure panicked while holding the connection. The
        // connection itself is fine — a statement or an uncommitted transaction is dropped and rolled
        // back with the panicking frame — so it is recovered, not `unwrap()`ed: that unwrap turned
        // one panic into a permanent outage of every store call until restart, the same failure the
        // usage-cache lock below already refuses to have.
        let conn = match self.conn.lock() {
            Ok(g) => g,
            Err(poisoned) => {
                self.conn.clear_poison();
                poisoned.into_inner()
            }
        };
        self.meter
            .record(DbOp::WriteLockWait, queued.elapsed(), None);
        // `total_changes` separates "the query got slower" from "the table got bigger": a write
        // family whose per-operation row count is climbing is a different finding from one whose
        // duration is.
        let rows_before = conn.total_changes();
        let started = Instant::now();
        let out = f(&conn);
        self.meter.record(
            op,
            started.elapsed(),
            Some(conn.total_changes().saturating_sub(rows_before)),
        );
        out
    }

    /// Run a **read-only** closure on a pooled connection, concurrently with any in-flight write.
    /// Falls back to the write connection when the pool is disabled. Unkeyed — see [`Self::with`].
    fn read<R>(&self, f: impl FnOnce(&Connection) -> R) -> R {
        self.read_op(DbOp::OtherRead, f)
    }

    /// [`Self::read`], attributed to a named operation family. Pool acquisition is its own key for
    /// the same reason the write-lock wait is.
    fn read_op<R>(&self, op: DbOp, f: impl FnOnce(&Connection) -> R) -> R {
        let queued = Instant::now();
        match self.readers.acquire() {
            Some(c) => {
                self.meter.record(DbOp::PoolAcquire, queued.elapsed(), None);
                let started = Instant::now();
                let out = f(&c);
                self.meter.record(op, started.elapsed(), None);
                out
            }
            // No pool (in-memory, or WAL unavailable): the read serializes on the write connection,
            // and `with_op` records both the wait and the operation.
            None => self.with_op(op, f),
        }
    }
}

/// Set the journal mode and report whether WAL actually took effect. `PRAGMA journal_mode` *returns
/// the resulting mode* rather than failing when it can't change it (network filesystems, in-memory
/// databases), so the answer has to be read back, not assumed — the read pool's correctness depends
/// on it. `wal == false` forces the rollback journal, which only the comparison harness asks for.
fn set_journal_mode(conn: &Connection, wal: bool) -> Result<bool> {
    let sql = if wal {
        "PRAGMA journal_mode=WAL"
    } else {
        "PRAGMA journal_mode=DELETE"
    };
    let mode: String = conn.query_row(sql, [], |r| r.get(0))?;
    Ok(mode.eq_ignore_ascii_case("wal"))
}

impl SqliteStore {
    /// The admission usage cache. A poisoned lock (an admission panicked mid-fold) is recovered by
    /// RESETTING the cache, not by trusting it: a bucket may be half-updated, and a rebuilt cache
    /// costs one full reload on the next admission — where an `unwrap()` here would have turned
    /// one panic into a permanent ingest outage, and a trusted half-fold into a wrong cap.
    fn usage_cache(&self) -> std::sync::MutexGuard<'_, usage_cache::UsageCache> {
        match self.usage_cache.lock() {
            Ok(g) => g,
            Err(poisoned) => {
                let mut g = poisoned.into_inner();
                g.reset();
                self.usage_cache.clear_poison();
                g
            }
        }
    }
}

impl SqliteStore {
    /// The reference backend: it implements every surface, which is why the conformance suite run
    /// against it is the definition of correct behaviour the other backends are held to.
    ///
    /// A const + a pure constructor (rather than only the trait method) so `tests/parity_doc.rs`
    /// can render the parity matrix without opening a database.
    pub const SURFACES: &'static [Surface] = Surface::ALL;

    /// This backend's manifest, independent of any live connection.
    pub fn manifest() -> Capabilities {
        // One locked write connection (+ the usage-cache lock) spans check-count-insert, within a
        // single process. The multi-process caveat is documented in docs/ARCHITECTURE.md.
        Capabilities::new("sqlite", Self::SURFACES, true)
    }
}

impl Store for SqliteStore {
    fn capabilities(&self) -> Capabilities {
        Self::manifest()
    }

    fn init_schema(&self) -> Result<()> {
        self.with(schema::apply)
    }

    // --- events ---
    fn insert_event(&self, ev: &LlmEvent) -> Result<()> {
        self.with_op(DbOp::EventsWrite, |c| events::insert(c, ev))
    }
    fn insert_event_checked(&self, ev: &LlmEvent) -> Result<Admission> {
        // Lock the usage cache *before* the connection (consistent order in both admission methods,
        // so no deadlock) and hold both across the check-count-insert — one atomic critical section.
        let mut cache = self.usage_cache();
        self.with_op(DbOp::EventsWrite, |c| {
            events::insert_checked(c, &mut cache, ev)
        })
    }
    fn insert_events_checked(&self, evs: &[LlmEvent]) -> Vec<Result<Admission>> {
        // One critical section for the whole batch: the cache + connection locks are held across every
        // item, so each accepted insert is already visible to the next item's usage read (no cap
        // bypass), and the check-then-insert stays atomic against concurrent ingest.
        //
        // One TRANSACTION for the whole batch too: without it every item is its own autocommit —
        // one fsync per event, so a 500-item batch held the global connection lock for ~500 fsyncs
        // (~0.5-2.5s of cluster-wide ingest stall) and the "efficient" batch path was worse than 500
        // interleaved single posts. A per-item failure (e.g. duplicate id) does not poison the
        // transaction — the survivors still commit, preserving the "previously-accepted items stay
        // committed" contract the batch response is built on. `unchecked_transaction` is sound here
        // because we already hold the connection mutex (same justification as `revenue::insert_batch`).
        //
        // Limit rules are also hoisted: fetched once per distinct project (a batch is single-project
        // by construction today) instead of re-queried per item.
        let mut cache = self.usage_cache();
        self.with_op(DbOp::EventsWrite, |c| {
            let tx = match c.unchecked_transaction() {
                Ok(tx) => tx,
                Err(e) => {
                    let msg = format!("batch begin failed: {e}");
                    return evs
                        .iter()
                        .map(|_| Err(StoreError::Other(msg.clone())))
                        .collect();
                }
            };
            let mut rules_by_project: std::collections::HashMap<&str, Vec<LimitRule>> =
                std::collections::HashMap::new();
            let mut out: Vec<Result<Admission>> = Vec::with_capacity(evs.len());
            for e in evs {
                let rules = match rules_by_project.entry(e.project_id.as_str()) {
                    std::collections::hash_map::Entry::Occupied(o) => o.into_mut(),
                    std::collections::hash_map::Entry::Vacant(v) => {
                        match limits::list(&tx, &e.project_id, true) {
                            Ok(r) => v.insert(r),
                            Err(err) => {
                                out.push(Err(err));
                                continue;
                            }
                        }
                    }
                };
                out.push(events::insert_checked_with_rules(&tx, &mut cache, e, rules));
            }
            if let Err(e) = tx.commit() {
                // The whole batch is lost (all-or-nothing beats a torn batch a client can't detect).
                // The usage cache folded the rolled-back rows in — and, worse, advanced its
                // `seen_rowid` past rowids SQLite will now hand to the NEXT events (`events.id` is a
                // TEXT key, so the implicit rowid is max+1 and a rollback frees it). Left alone, those
                // events would never be counted: an under-count, the unsafe direction, for as long as
                // the process lived. There is no periodic rebuild, so the reset is done here.
                cache.reset();
                let msg = format!("batch commit failed: {e}");
                return evs
                    .iter()
                    .map(|_| Err(StoreError::Other(msg.clone())))
                    .collect();
            }
            out
        })
    }
    fn list_events(&self, project: Scope<'_>, limit: usize) -> Result<Vec<LlmEvent>> {
        let project = project.project();
        self.read_op(DbOp::EventsRead, |c| events::list(c, project, limit))
    }
    fn list_events_filtered(
        &self,
        project: Scope<'_>,
        filter: &EventFilter,
        limit: usize,
    ) -> Result<EventPage> {
        let project = project.project();
        self.read_op(DbOp::EventsRead, |c| {
            events::list_filtered(c, project, filter, limit)
        })
    }
    fn cost_summary(&self, project: Scope<'_>) -> Result<Vec<CostRow>> {
        let project = project.project();
        self.read_op(DbOp::UsageRead, |c| events::cost_summary(c, project))
    }
    fn rollup(&self, q: &RollupQuery<'_>) -> Result<Vec<RollupRow>> {
        self.read_op(DbOp::UsageRead, |c| rollup::rollup(c, q))
    }
    fn cost_summary_windowed(
        &self,
        project: Scope<'_>,
        since: Option<Timestamp>,
        until: Option<Timestamp>,
    ) -> Result<Vec<CostRow>> {
        let project = project.project();
        self.read_op(DbOp::UsageRead, |c| {
            events::cost_summary_windowed(c, project, since, until)
        })
    }
    fn usecase_costs(
        &self,
        project: Scope<'_>,
        since: Option<Timestamp>,
    ) -> Result<Vec<UseCaseCostRow>> {
        let project = project.project();
        self.read_op(DbOp::UsageRead, |c| {
            events::usecase_costs(c, project, since)
        })
    }
    fn usage_since(&self, project: &str, since: Timestamp) -> Result<Usage> {
        self.read_op(DbOp::UsageRead, |c| events::usage_since(c, project, since))
    }
    fn usage_since_scoped(
        &self,
        project: &str,
        since: Timestamp,
        scope: &LimitScope,
    ) -> Result<Usage> {
        // A `Model` scope's membership is wider than `WHERE model = ?` (canonical family), so the
        // ledger has to fold the same way the gate does — one authority, in `scope_usage`. Every
        // other dimension keeps its indexed equality query: there, exact IS the matcher.
        if scope.folds_canonical_family() {
            return crate::scope_usage::usage_for_scope(
                |q| self.rollup(q),
                project,
                since,
                None,
                scope,
            );
        }
        self.read_op(DbOp::UsageRead, |c| {
            events::usage_since_scoped(c, project, since, scope)
        })
    }
    fn usage_by_scope(
        &self,
        project: &str,
        since: Timestamp,
        kind: &str,
    ) -> Result<Vec<ScopeUsage>> {
        self.read_op(DbOp::UsageRead, |c| {
            events::usage_by_scope(c, project, since, kind)
        })
    }
    fn redaction_posture(
        &self,
        project: Scope<'_>,
        since: Timestamp,
    ) -> Result<Vec<RedactionPostureRow>> {
        let project = project.project();
        self.read_op(DbOp::EventsRead, |c| redaction::posture(c, project, since))
    }
    fn daily_usage(
        &self,
        project: &str,
        since: Timestamp,
        until: Timestamp,
    ) -> Result<Vec<DailyUsage>> {
        self.read_op(DbOp::UsageRead, |c| {
            forecast::daily_usage(c, project, since, until)
        })
    }
    fn daily_cost_by_dimension(
        &self,
        project: Scope<'_>,
        dim: &str,
        since: Timestamp,
        until: Timestamp,
    ) -> Result<Vec<DailyDimCost>> {
        let project = project.project();
        self.read_op(DbOp::UsageRead, |c| {
            forecast::daily_cost_by_dimension(c, project, dim, since, until)
        })
    }
    fn get_event(&self, scope: Scope<'_>, id: &str) -> Result<Option<LlmEvent>> {
        self.read_op(DbOp::EventsRead, |c| events::get(c, scope.project(), id))
    }

    // --- traces ---
    fn list_traces(&self, project: Scope<'_>, limit: usize) -> Result<Vec<TraceSummary>> {
        let project = project.project();
        self.read_op(DbOp::TracesRead, |c| {
            events::list_trace_summaries(c, project, limit)
        })
    }
    fn list_traces_filtered(
        &self,
        project: Scope<'_>,
        filter: &TraceFilter,
        limit: usize,
    ) -> Result<TracePage> {
        let project = project.project();
        self.read_op(DbOp::TracesRead, |c| {
            events::list_trace_summaries_filtered(c, project, filter, limit)
        })
    }
    fn list_trace_events(
        &self,
        project: Scope<'_>,
        trace_id: &str,
        max_spans: usize,
    ) -> Result<TraceEvents> {
        let project = project.project();
        self.read_op(DbOp::TracesRead, |c| {
            events::list_by_trace(c, project, trace_id, max_spans)
        })
    }
    fn list_trace_scores(&self, project: Scope<'_>, trace_id: &str) -> Result<Vec<Score>> {
        let project = project.project();
        self.read_op(DbOp::TracesRead, |c| {
            scores::list_by_trace(c, project, trace_id)
        })
    }

    // --- scores ---
    fn insert_score(&self, s: &Score) -> Result<()> {
        self.with_op(DbOp::ScoresWrite, |c| scores::insert(c, s))
    }
    fn get_score(&self, scope: Scope<'_>, id: &str) -> Result<Option<Score>> {
        self.read_op(DbOp::ScoresRead, |c| scores::get(c, scope.project(), id))
    }
    fn list_scores(&self, project: Scope<'_>, limit: usize) -> Result<Vec<Score>> {
        let project = project.project();
        self.read_op(DbOp::ScoresRead, |c| scores::list(c, project, limit))
    }
    fn list_scores_filtered(
        &self,
        project: Scope<'_>,
        filter: &ScoreFilter,
        limit: usize,
    ) -> Result<Vec<Score>> {
        let project = project.project();
        self.read_op(DbOp::ScoresRead, |c| {
            scores::list_filtered(c, project, filter, limit)
        })
    }
    fn list_run_scores(
        &self,
        run_id: &str,
        project: Scope<'_>,
        limit: usize,
    ) -> Result<Vec<Score>> {
        let project = project.project();
        self.read_op(DbOp::ScoresRead, |c| {
            scores::list_by_run(c, run_id, project, limit)
        })
    }
    fn scored_event_ids(&self, scope: Scope<'_>, event_ids: &[String]) -> Result<Vec<String>> {
        self.read_op(DbOp::ScoresRead, |c| {
            scores::scored_event_ids(c, scope.project(), event_ids)
        })
    }
    fn list_unscored_events(
        &self,
        project: Scope<'_>,
        prompt: Option<&str>,
        limit: usize,
    ) -> Result<Vec<LlmEvent>> {
        let project = project.project();
        self.read_op(DbOp::EventsRead, |c| {
            unscored::list_unscored(c, project, prompt, limit)
        })
    }
    /// Verdicts grouped by a value on the joined event row (M23) — the served-version quality
    /// ledger. See the trait for the semantics every backend matches.
    fn score_summary_by_dimension(
        &self,
        project: Scope<'_>,
        dim: Dimension,
        since: Timestamp,
        until: Option<Timestamp>,
        rubric_id: Option<&str>,
    ) -> Result<Vec<ScoreSummaryRow>> {
        let project = project.project();
        self.read_op(DbOp::ScoresRead, |c| {
            score_summary::score_summary(c, project, dim, since, until, rubric_id)
        })
    }

    // --- projects / api keys / limits ---
    fn create_project(&self, p: &Project) -> Result<()> {
        self.with(|c| projects::create(c, p))
    }
    fn update_project(&self, p: &Project) -> Result<bool> {
        self.with(|c| projects::update(c, p))
    }
    fn get_project(&self, id: &str) -> Result<Option<Project>> {
        self.read(|c| projects::get(c, id))
    }
    fn list_projects(&self) -> Result<Vec<Project>> {
        self.read(projects::list)
    }
    fn create_api_key(&self, k: &ApiKey) -> Result<()> {
        self.with(|c| projects::create_key(c, k))
    }
    fn find_api_key_by_prefix(&self, prefix: &str) -> Result<Option<ApiKey>> {
        self.read(|c| projects::find_key_by_prefix(c, prefix))
    }
    fn touch_api_key(&self, id: &str, when: Timestamp) -> Result<()> {
        self.with(|c| projects::touch_key(c, id, when))
    }
    fn list_api_keys(&self, project: &str) -> Result<Vec<ApiKey>> {
        self.read(|c| projects::list_keys(c, project))
    }
    fn set_api_key_revoked(&self, id: &str, revoked: bool) -> Result<bool> {
        self.with(|c| projects::set_key_revoked(c, id, revoked))
    }
    fn set_api_key_expiry(&self, id: &str, when: Option<Timestamp>) -> Result<bool> {
        self.with(|c| projects::set_key_expiry(c, id, when))
    }
    fn create_limit_rule(&self, r: &LimitRule) -> Result<()> {
        self.with(|c| limits::create(c, r))
    }
    fn list_limit_rules(&self, project: &str, only_enabled: bool) -> Result<Vec<LimitRule>> {
        self.read(|c| limits::list(c, project, only_enabled))
    }
    fn get_limit_rule(&self, scope: Scope<'_>, id: &str) -> Result<Option<LimitRule>> {
        self.read(|c| limits::get(c, scope.project(), id))
    }
    fn update_limit_rule(&self, scope: Scope<'_>, r: &LimitRule) -> Result<bool> {
        self.with(|c| limits::update(c, scope.project(), r))
    }
    fn create_margin_policy(&self, p: &lighttrack_core::MarginPolicy) -> Result<()> {
        self.with(|c| margin_policies::create(c, p))
    }
    fn list_margin_policies(
        &self,
        project: &str,
        only_enabled: bool,
    ) -> Result<Vec<lighttrack_core::MarginPolicy>> {
        self.read(|c| margin_policies::list(c, project, only_enabled))
    }
    fn get_margin_policy(
        &self,
        scope: Scope<'_>,
        id: &str,
    ) -> Result<Option<lighttrack_core::MarginPolicy>> {
        self.read(|c| margin_policies::get(c, scope.project(), id))
    }
    fn delete_margin_policy(&self, scope: Scope<'_>, id: &str) -> Result<bool> {
        self.with(|c| margin_policies::delete(c, scope.project(), id))
    }

    fn delete_limit_rule(&self, scope: Scope<'_>, id: &str) -> Result<bool> {
        self.with(|c| limits::delete(c, scope.project(), id))
    }

    // --- benchmarks ---
    fn create_benchmark(&self, b: &Benchmark) -> Result<()> {
        self.with(|c| benchmarks::create(c, b))
    }
    fn get_benchmark(&self, scope: Scope<'_>, id: &str) -> Result<Option<Benchmark>> {
        self.read(|c| benchmarks::get(c, scope.project(), id))
    }
    fn list_benchmarks(&self, project: &str) -> Result<Vec<Benchmark>> {
        self.read(|c| benchmarks::list(c, project))
    }
    fn create_benchmark_run(&self, r: &BenchmarkRun) -> Result<()> {
        self.with(|c| benchmarks::create_run(c, r))
    }
    fn list_benchmark_runs(
        &self,
        scope: Scope<'_>,
        benchmark_id: &str,
    ) -> Result<Vec<BenchmarkRun>> {
        self.read(|c| benchmarks::list_runs(c, scope.project(), benchmark_id))
    }

    // --- prices ---
    fn upsert_price(&self, p: &ModelPriceRow) -> Result<()> {
        self.with(|c| prices::upsert(c, p))
    }
    fn seed_prices(&self, rows: &[ModelPriceRow]) -> Result<()> {
        self.with(|c| prices::seed(c, rows))
    }
    fn list_prices(&self) -> Result<Vec<ModelPriceRow>> {
        self.read(prices::list)
    }
    fn list_price_history(&self, provider: &str, model: &str) -> Result<Vec<ModelPriceRow>> {
        self.read(|c| prices::history(c, provider, model))
    }
    fn fill_unpriced_cost(&self, f: &crate::pricing::PriceFill<'_>) -> Result<u64> {
        self.with_op(DbOp::EventsWrite, |c| price_fill::fill(c, f))
    }

    // --- datasets ---
    fn create_dataset(&self, d: &Dataset) -> Result<()> {
        self.with(|c| datasets::create(c, d))
    }
    fn get_dataset(&self, scope: Scope<'_>, id: &str) -> Result<Option<Dataset>> {
        self.read(|c| datasets::get(c, scope.project(), id))
    }
    fn list_datasets(&self, project: Scope<'_>) -> Result<Vec<Dataset>> {
        self.read(|c| datasets::list(c, project.project()))
    }
    fn set_dataset_frozen(&self, scope: Scope<'_>, id: &str, frozen: bool) -> Result<()> {
        self.with(|c| datasets::set_frozen(c, scope.project(), id, frozen))
    }
    fn create_dataset_item(&self, item: &DatasetItem) -> Result<()> {
        self.with(|c| datasets::create_item(c, item))
    }
    fn list_dataset_items(&self, scope: Scope<'_>, dataset_id: &str) -> Result<Vec<DatasetItem>> {
        self.read(|c| datasets::list_items(c, scope.project(), dataset_id))
    }

    // --- rubrics ---
    fn create_rubric(&self, r: &Rubric) -> Result<()> {
        self.with(|c| rubrics::create(c, r))
    }
    fn get_rubric(&self, scope: Scope<'_>, id: &str) -> Result<Option<Rubric>> {
        self.read(|c| rubrics::get(c, scope.project(), id))
    }
    fn list_rubrics(&self, project: &str) -> Result<Vec<Rubric>> {
        self.read(|c| rubrics::list(c, project))
    }

    // --- use-case registry ---
    fn upsert_use_case(&self, u: &UseCase) -> Result<()> {
        self.with(|c| use_cases::upsert(c, u))
    }
    fn get_use_case(&self, project: &str, key: &str) -> Result<Option<UseCase>> {
        self.read(|c| use_cases::get(c, project, key))
    }
    fn list_use_cases(&self, project: &str) -> Result<Vec<UseCase>> {
        self.read(|c| use_cases::list(c, project))
    }
    fn delete_use_case(&self, project: &str, key: &str) -> Result<bool> {
        self.with(|c| use_cases::delete(c, project, key))
    }
    fn observed_use_case_names(
        &self,
        project: &str,
        since: Option<&str>,
    ) -> Result<Vec<(String, u64, Vec<String>)>> {
        self.read(|c| use_cases::observed(c, project, since))
    }
    fn list_benchmarks_for_use_case(&self, project: &str, key: &str) -> Result<Vec<Benchmark>> {
        self.read(|c| use_case_evidence::benchmarks_for(c, project, key))
    }
    fn use_case_evidence(&self, project: &str) -> Result<Vec<crate::UseCaseEvidenceRow>> {
        self.read(|c| use_case_evidence::latest(c, project))
    }

    // --- jobs ---
    fn create_job(&self, j: &Job) -> Result<()> {
        self.with_op(DbOp::JobsWrite, |c| jobs::create(c, j))
    }
    fn claim_job(&self, stale_before: Timestamp, kinds: &[&str]) -> Result<Option<Job>> {
        self.with_op(DbOp::JobsWrite, |c| jobs::claim(c, stale_before, kinds))
    }
    fn cancel_job(&self, scope: Scope<'_>, id: &str) -> Result<Option<JobCancel>> {
        self.with_op(DbOp::JobsWrite, |c| jobs::cancel(c, scope.project(), id))
    }
    fn create_benchmark_matrix(&self, m: &BenchmarkMatrix) -> Result<()> {
        self.with(|c| benchmark_matrices::insert(c, m))
    }
    fn get_benchmark_matrix(
        &self,
        scope: Scope<'_>,
        benchmark_id: &str,
        matrix_id: Option<&str>,
    ) -> Result<Option<BenchmarkMatrix>> {
        self.read(|c| benchmark_matrices::get(c, scope.project(), benchmark_id, matrix_id))
    }
    fn list_benchmark_matrices(
        &self,
        scope: Scope<'_>,
        benchmark_id: &str,
        limit: usize,
    ) -> Result<Vec<BenchmarkMatrix>> {
        self.read(|c| benchmark_matrices::list(c, scope.project(), benchmark_id, limit))
    }
    fn update_job_progress(
        &self,
        id: &str,
        progress: &str,
        fence: Option<Timestamp>,
    ) -> Result<JobProgress> {
        self.with_op(DbOp::JobsWrite, |c| {
            jobs::update_progress(c, id, progress, fence)
        })
    }
    fn renew_job_lease(&self, id: &str, fence: Timestamp) -> Result<Option<Timestamp>> {
        self.with_op(DbOp::JobsWrite, |c| jobs::renew_lease(c, id, fence))
    }
    fn finish_job(
        &self,
        id: &str,
        status: &str,
        result: &Value,
        error: Option<&str>,
        fence: Option<Timestamp>,
    ) -> Result<JobFinish> {
        self.with_op(DbOp::JobsWrite, |c| {
            jobs::finish(c, id, status, result, error, fence)
        })
    }
    fn get_job(&self, scope: Scope<'_>, id: &str) -> Result<Option<Job>> {
        self.read_op(DbOp::JobsRead, |c| jobs::get(c, scope.project(), id))
    }
    fn list_jobs(&self, scope: Scope<'_>, status: Option<&str>, limit: usize) -> Result<Vec<Job>> {
        self.read_op(DbOp::JobsRead, |c| {
            jobs::list(c, scope.project(), status, limit)
        })
    }

    // --- stored schedules ---
    fn create_schedule(&self, s: &Schedule) -> Result<()> {
        self.with(|c| schedules::create(c, s))
    }
    fn get_schedule(&self, scope: Scope<'_>, id: &str) -> Result<Option<Schedule>> {
        self.read(|c| schedules::get(c, scope.project(), id))
    }
    fn list_schedules(&self, project: &str) -> Result<Vec<Schedule>> {
        self.read(|c| schedules::list(c, project))
    }
    fn update_schedule(&self, scope: Scope<'_>, s: &Schedule) -> Result<bool> {
        self.with(|c| schedules::update(c, scope.project(), s))
    }
    fn delete_schedule(&self, scope: Scope<'_>, id: &str) -> Result<bool> {
        self.with(|c| schedules::delete(c, scope.project(), id))
    }
    fn due_schedules(&self, now: Timestamp) -> Result<Vec<Schedule>> {
        self.read(|c| schedules::due(c, now))
    }

    // --- prompt registry ---
    fn create_prompt(&self, p: &Prompt) -> Result<()> {
        self.with(|c| prompts::create(c, p))
    }
    fn update_prompt(&self, p: &Prompt) -> Result<()> {
        self.with(|c| prompts::update(c, p))
    }
    fn get_prompt(&self, project: &str, name: &str) -> Result<Option<Prompt>> {
        self.read(|c| prompts::get(c, project, name))
    }
    fn get_prompt_by_id(&self, scope: Scope<'_>, id: &str) -> Result<Option<Prompt>> {
        self.read(|c| prompts::get_by_id(c, scope.project(), id))
    }
    fn list_prompts(&self, project: &str) -> Result<Vec<Prompt>> {
        self.read(|c| prompts::list(c, project))
    }
    fn create_prompt_version(&self, v: &PromptVersion) -> Result<()> {
        self.with(|c| prompts::create_version(c, v))
    }
    fn get_prompt_version(
        &self,
        scope: Scope<'_>,
        prompt_id: &str,
        version: u32,
    ) -> Result<Option<PromptVersion>> {
        self.read(|c| prompts::get_version(c, scope.project(), prompt_id, version))
    }
    fn list_prompt_versions(
        &self,
        scope: Scope<'_>,
        prompt_id: &str,
    ) -> Result<Vec<PromptVersion>> {
        self.read(|c| prompts::list_versions(c, scope.project(), prompt_id))
    }

    // --- revenue + margin (Phase 1 profit tracking) ---
    fn insert_revenue_event(&self, ev: &RevenueEvent) -> Result<()> {
        self.with(|c| revenue::insert(c, ev))
    }
    fn insert_revenue_events(&self, evs: &[RevenueEvent]) -> Result<()> {
        self.with(|c| revenue::insert_batch(c, evs))
    }
    fn list_revenue_events(
        &self,
        project: Scope<'_>,
        since: Timestamp,
        until: Timestamp,
    ) -> Result<Vec<RevenueEvent>> {
        let project = project.project();
        self.read(|c| revenue::list(c, project, since, until))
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
        // Through the write connection even for a dry run: the two counts it reports must come from
        // one consistent view, and a dry run whose numbers a concurrent sync moved under it is a
        // preview of something that never happens.
        self.with(|c| revenue::reprice(c, project, currency, rate, version, dry_run))
    }
    fn cost_by_dimension(
        &self,
        project: Scope<'_>,
        dim: &str,
        since: Timestamp,
        until: Timestamp,
    ) -> Result<Vec<CostByDimension>> {
        let project = project.project();
        self.read_op(DbOp::UsageRead, |c| {
            revenue::cost_by_dimension(c, project, dim, since, until)
        })
    }
    fn tokens_by_dimension(
        &self,
        project: Scope<'_>,
        dim: &str,
        since: Timestamp,
        until: Timestamp,
    ) -> Result<Vec<TokensByDimension>> {
        let project = project.project();
        self.read_op(DbOp::UsageRead, |c| {
            revenue::tokens_by_dimension(c, project, dim, since, until)
        })
    }
    fn customer_cost_by_model(
        &self,
        project: Scope<'_>,
        customer: &str,
        since: Timestamp,
        until: Timestamp,
    ) -> Result<Vec<CustomerCostRow>> {
        let project = project.project();
        self.read_op(DbOp::UsageRead, |c| {
            revenue::customer_cost_by_model(c, project, customer, since, until)
        })
    }
    fn customer_cost_by_name(
        &self,
        project: Scope<'_>,
        customer: &str,
        since: Timestamp,
        until: Timestamp,
    ) -> Result<Vec<CustomerCostRow>> {
        let project = project.project();
        self.read_op(DbOp::UsageRead, |c| {
            revenue::customer_cost_by_name(c, project, customer, since, until)
        })
    }

    // --- cloud→device relay queue ---
    fn create_relay_task(&self, t: &RelayTask) -> Result<()> {
        self.with(|c| relay::create(c, t))
    }
    fn get_relay_task(&self, scope: Scope<'_>, id: &str) -> Result<Option<RelayTask>> {
        self.read(|c| relay::get(c, scope.project(), id))
    }
    fn find_relay_task_by_key(&self, project: &str, key: &str) -> Result<Option<RelayTask>> {
        self.read(|c| relay::find_by_key(c, project, key))
    }
    fn list_relay_tasks(
        &self,
        project: Scope<'_>,
        status: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RelayTask>> {
        let project = project.project();
        self.read(|c| relay::list(c, project, status, limit))
    }
    fn list_relay_tasks_by_action(
        &self,
        project: Scope<'_>,
        action_type: &str,
        status: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RelayTask>> {
        let project = project.project();
        self.read(|c| relay::list_by_action(c, project, action_type, status, limit))
    }
    fn lease_relay_tasks(
        &self,
        device: &str,
        capabilities: &[String],
        lease_secs: i64,
        max: usize,
    ) -> Result<Vec<RelayTask>> {
        self.with(|c| relay::lease(c, device, capabilities, lease_secs, max))
    }
    fn sweep_relay_dead(&self) -> Result<Vec<RelayTask>> {
        self.with(relay::sweep_dead)
    }
    fn settle_relay_task(
        &self,
        id: &str,
        fence: Option<Timestamp>,
        outcome: &RelayOutcome,
    ) -> Result<RelaySettle> {
        self.with(|c| relay_lease::settle(c, id, fence, outcome))
    }
    fn renew_relay_lease(&self, id: &str, fence: Timestamp, lease_secs: i64) -> Result<LeaseHeld> {
        self.with(|c| relay_lease::renew(c, id, fence, lease_secs))
    }
    fn update_relay_progress(
        &self,
        id: &str,
        fence: Timestamp,
        progress: &str,
    ) -> Result<LeaseHeld> {
        self.with(|c| relay_lease::update_progress(c, id, fence, progress))
    }
    fn cancel_relay_task(&self, scope: Scope<'_>, id: &str) -> Result<Option<RelayCancel>> {
        self.with(|c| relay_lease::cancel(c, scope.project(), id))
    }

    // --- collective model intelligence ---
    fn upsert_collective_entry(&self, e: &CollectiveEntry) -> Result<()> {
        self.with(|c| collective::upsert(c, e))
    }
    fn delete_collective_entries(&self, contributor_id: &str) -> Result<u64> {
        self.with(|c| collective::delete(c, contributor_id))
    }
    fn list_collective_entries(&self) -> Result<Vec<CollectiveEntry>> {
        self.read(collective::list)
    }
    fn purge_collective_entries_before(&self, cutoff: Timestamp) -> Result<u64> {
        self.with(|c| collective::purge_before(c, cutoff))
    }
    fn replace_collective_contribution(
        &self,
        contributor_id: &str,
        entries: &[CollectiveEntry],
        purge_before: Option<Timestamp>,
    ) -> Result<ReplaceAck> {
        self.with(|c| collective::replace(c, contributor_id, entries, purge_before))
    }
    fn latest_collective_receipt(&self, contributor_id: &str) -> Result<Option<Timestamp>> {
        self.read(|c| collective::latest_receipt(c, contributor_id))
    }
    fn list_collective_entries_filtered(
        &self,
        f: &CollectiveFilter,
    ) -> Result<Vec<CollectiveEntry>> {
        self.read(|c| collective::list_filtered(c, f))
    }

    // --- the contributor-side contribution ledger (M22) ---
    fn insert_contribution(&self, c: &ContributionRecord) -> Result<()> {
        self.with(|conn| contributions::insert(conn, c))
    }
    fn list_contributions(
        &self,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<Vec<ContributionRecord>> {
        self.read(|conn| contributions::list(conn, limit, cursor))
    }
    fn latest_contribution(&self, hub_url_hash: &str) -> Result<Option<ContributionRecord>> {
        self.read(|conn| contributions::latest(conn, hub_url_hash))
    }

    // --- storage accounting + lossless maintenance (see [`maintenance`]) ---
    fn storage_report(&self) -> Result<StorageReport> {
        // A pooled reader: the accounting walk is read-only and must not queue behind ingest — an
        // operator asking "why is my disk full" during a busy period is exactly when it matters.
        let path = self.path.clone();
        self.read_op(DbOp::Maintenance, |c| {
            maintenance::report(c, path.as_deref())
        })
    }

    fn db_metrics(&self) -> Result<DbMetricsReport> {
        Ok(self.meter.report())
    }

    fn maintenance_pass(&self, req: MaintenanceRequest) -> Result<MaintenancePass> {
        // The write connection, because a checkpoint and a vacuum are writers. One chunk per call:
        // the lock is released before the caller re-reads its activity gauge, never held across it.
        self.with_op(DbOp::Maintenance, |c| maintenance::pass(c, req))
    }

    // --- the relay device fleet (M18, see [`devices`]) ---
    fn create_device(&self, d: &Device) -> Result<()> {
        self.with(|c| devices::create(c, d))
    }
    fn get_device(&self, scope: Scope<'_>, id: &str) -> Result<Option<Device>> {
        self.read(|c| devices::get(c, scope.project(), id))
    }
    fn list_devices(&self, project: Scope<'_>) -> Result<Vec<Device>> {
        let project = project.project();
        self.read(|c| devices::list(c, project))
    }
    fn find_device_by_key_prefix(&self, prefix: &str) -> Result<Option<Device>> {
        self.read(|c| devices::find_by_key_prefix(c, prefix))
    }
    fn touch_device(
        &self,
        id: &str,
        capabilities: &[String],
        agent_version: Option<&str>,
    ) -> Result<()> {
        self.with(|c| devices::touch(c, id, capabilities, agent_version))
    }
    fn revoke_device(&self, scope: Scope<'_>, id: &str) -> Result<bool> {
        self.with(|c| devices::revoke(c, scope.project(), id))
    }
    fn count_eligible_devices(&self, action_type: &str) -> Result<DeviceEligibility> {
        self.read(|c| devices::count_eligible(c, action_type))
    }

    // --- alert ledger + routing (M3) ---
    fn insert_alert_dedup(
        &self,
        a: &Alert,
        cooldown: std::time::Duration,
    ) -> Result<AlertAdmission> {
        // The write connection: this is the cooldown gate, and it decides nothing unless the
        // look-back and the insert share one critical section.
        self.with(|c| alerts::insert_dedup(c, a, cooldown))
    }
    fn mark_delivery(&self, alert_id: &str, d: &Delivery) -> Result<bool> {
        self.with(|c| alerts::mark_delivery(c, alert_id, d))
    }
    fn list_alerts(&self, f: &AlertFilter) -> Result<Vec<Alert>> {
        self.read(|c| alerts::list(c, f))
    }
    fn get_alert(&self, scope: Scope<'_>, id: &str) -> Result<Option<Alert>> {
        self.read(|c| alerts::get(c, scope.project(), id))
    }
    fn ack_alert(&self, scope: Scope<'_>, id: &str, by: &str, at: Timestamp) -> Result<bool> {
        self.with(|c| alerts::ack(c, scope.project(), id, by, at))
    }
    fn attach_alert_resolution(
        &self,
        scope: Scope<'_>,
        id: &str,
        resolution: &Value,
    ) -> Result<bool> {
        self.with(|c| alerts::attach_resolution(c, scope.project(), id, resolution))
    }

    fn create_alert_channel(&self, c: &AlertChannel) -> Result<()> {
        self.with(|conn| alert_channels::create(conn, c))
    }
    fn get_alert_channel(&self, scope: Scope<'_>, id: &str) -> Result<Option<AlertChannel>> {
        self.read(|c| alert_channels::get(c, scope.project(), id))
    }
    fn list_alert_channels(&self, project: Scope<'_>) -> Result<Vec<AlertChannel>> {
        let project = project.project();
        self.read(|c| alert_channels::list(c, project))
    }
    fn delete_alert_channel(&self, scope: Scope<'_>, id: &str) -> Result<bool> {
        self.with(|c| alert_channels::delete(c, scope.project(), id))
    }
    fn rotate_alert_channel_secret(
        &self,
        scope: Scope<'_>,
        id: &str,
        new_secret_hash: &str,
        prev_valid_until: Timestamp,
    ) -> Result<Option<AlertChannel>> {
        self.with(|c| {
            alert_channels::rotate_secret(c, scope.project(), id, new_secret_hash, prev_valid_until)
        })
    }

    // --- the human verdict ledger + calibration history (M11) ---
    fn insert_label(&self, l: &Label) -> Result<()> {
        self.with_op(DbOp::ScoresWrite, |c| labels::insert(c, l))
    }
    fn list_labels(&self, f: &LabelFilter) -> Result<Vec<Label>> {
        self.read_op(DbOp::ScoresRead, |c| labels::list(c, f))
    }
    fn labels_for_dataset(&self, scope: Scope<'_>, dataset_id: &str) -> Result<Vec<Label>> {
        self.read_op(DbOp::ScoresRead, |c| {
            labels::for_dataset(c, scope.project(), dataset_id)
        })
    }
    fn insert_calibration(&self, c: &CalibrationRecord) -> Result<()> {
        self.with_op(DbOp::ScoresWrite, |conn| calibrations::insert(conn, c))
    }
    fn latest_calibration(
        &self,
        project: &str,
        rubric_id: Option<&str>,
        judge: &str,
        dimension: Option<&str>,
    ) -> Result<Option<CalibrationRecord>> {
        self.read_op(DbOp::ScoresRead, |c| {
            calibrations::latest(
                c,
                project,
                rubric_id,
                judge,
                dimension,
                calibrations::Measured::Human,
            )
        })
    }
    fn list_calibrations(
        &self,
        project: Scope<'_>,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<Vec<CalibrationRecord>> {
        let project = project.project();
        self.read_op(DbOp::ScoresRead, |c| {
            calibrations::list(c, project, limit, cursor)
        })
    }

    // --- label sessions ---
    fn insert_label_session(&self, s: &lighttrack_core::LabelSession) -> Result<()> {
        self.with_op(DbOp::ScoresWrite, |c| label_sessions::insert(c, s))
    }
    fn get_label_session(
        &self,
        scope: Scope<'_>,
        id: &str,
    ) -> Result<Option<lighttrack_core::LabelSession>> {
        self.read_op(DbOp::ScoresRead, |c| {
            label_sessions::get(c, scope.project(), id)
        })
    }
    fn list_label_sessions(
        &self,
        scope: Scope<'_>,
        limit: usize,
    ) -> Result<Vec<lighttrack_core::LabelSession>> {
        self.read_op(DbOp::ScoresRead, |c| {
            label_sessions::list(c, scope.project(), limit)
        })
    }
    fn finish_label_session(
        &self,
        scope: Scope<'_>,
        id: &str,
        end: &lighttrack_core::SessionEnd,
    ) -> Result<bool> {
        self.with_op(DbOp::ScoresWrite, |c| {
            label_sessions::finish(c, scope.project(), id, end)
        })
    }

    // --- judge forge ---
    fn insert_label_split(&self, s: &lighttrack_core::LabelSplit) -> Result<()> {
        self.with_op(DbOp::ScoresWrite, |c| judge_forge::insert_split(c, s))
    }
    fn get_label_split(
        &self,
        scope: Scope<'_>,
        id: &str,
    ) -> Result<Option<lighttrack_core::LabelSplit>> {
        self.read_op(DbOp::ScoresRead, |c| {
            judge_forge::get_split(c, scope.project(), id)
        })
    }
    fn list_label_splits(
        &self,
        scope: Scope<'_>,
        rubric_id: &str,
        limit: usize,
    ) -> Result<Vec<lighttrack_core::LabelSplit>> {
        self.read_op(DbOp::ScoresRead, |c| {
            judge_forge::list_splits(c, scope.project(), rubric_id, limit)
        })
    }
    fn unseal_label_split(
        &self,
        scope: Scope<'_>,
        id: &str,
        unseal: &lighttrack_core::SplitUnseal,
    ) -> Result<bool> {
        self.with_op(DbOp::ScoresWrite, |c| {
            judge_forge::unseal(c, scope.project(), id, unseal)
        })
    }
    fn accept_label_split(&self, scope: Scope<'_>, id: &str, rubric_id: &str) -> Result<bool> {
        self.with_op(DbOp::ScoresWrite, |c| {
            judge_forge::accept(c, scope.project(), id, rubric_id)
        })
    }
    fn insert_judge_trial(&self, t: &lighttrack_core::JudgeTrial) -> Result<()> {
        self.with_op(DbOp::ScoresWrite, |c| judge_forge::insert_trial(c, t))
    }
    fn list_judge_trials(
        &self,
        scope: Scope<'_>,
        split_id: &str,
    ) -> Result<Vec<lighttrack_core::JudgeTrial>> {
        self.read_op(DbOp::ScoresRead, |c| {
            judge_forge::list_trials(c, scope.project(), split_id)
        })
    }

    // --- eval corpus lineage (M24) ---
    fn fork_dataset(&self, scope: Scope<'_>, id: &str) -> Result<Dataset> {
        self.with(|c| dataset_fork::fork(c, scope.project(), id))
    }
    fn import_dataset_items(
        &self,
        scope: Scope<'_>,
        dataset_id: &str,
        spec: &lighttrack_core::ImportSpec,
    ) -> Result<u32> {
        self.with(|c| dataset_import::import(c, scope.project(), dataset_id, spec))
    }
    fn list_dataset_versions(&self, scope: Scope<'_>, name: &str) -> Result<Vec<Dataset>> {
        self.read(|c| dataset_fork::versions(c, scope.project(), name))
    }
    fn insert_tool_calls(&self, calls: &[lighttrack_core::ToolCall]) -> Vec<Result<()>> {
        self.with(|c| tool_calls::insert(c, calls))
    }
    fn list_tool_calls(
        &self,
        project: Scope<'_>,
        filter: &crate::ToolCallFilter,
        limit: usize,
    ) -> Result<crate::ToolCallPage> {
        self.read(|c| tool_calls::list(c, project.project(), filter, limit))
    }
    fn tool_call_stats(
        &self,
        project: Scope<'_>,
        filter: &crate::ToolCallFilter,
    ) -> Result<Vec<lighttrack_core::ToolCallStats>> {
        self.read(|c| tool_calls::stats(c, project.project(), filter))
    }
    fn trace_tool_calls(
        &self,
        project: Scope<'_>,
        trace_id: &str,
    ) -> Result<Vec<lighttrack_core::ToolCall>> {
        self.read(|c| tool_calls::for_trace(c, project.project(), trace_id))
    }

    // --- the outcome ledger (track residue, M32) ---
    fn insert_outcome(&self, o: &lighttrack_core::Outcome) -> Result<()> {
        self.with_op(DbOp::ScoresWrite, |c| outcomes::insert(c, o))
    }
    fn list_outcomes(
        &self,
        f: &lighttrack_core::OutcomeFilter,
    ) -> Result<Vec<lighttrack_core::Outcome>> {
        self.read_op(DbOp::ScoresRead, |c| outcomes::list(c, f))
    }
    fn count_outcomes_by_signal(
        &self,
        scope: Scope<'_>,
        f: &lighttrack_core::OutcomeFilter,
    ) -> Result<Vec<lighttrack_core::OutcomeSignalCount>> {
        self.read_op(DbOp::ScoresRead, |c| {
            outcomes::count_by_signal(c, scope.project(), f)
        })
    }
    fn put_outcome_policy(&self, p: &lighttrack_core::OutcomePolicy) -> Result<()> {
        self.with_op(DbOp::ScoresWrite, |c| outcome_policies::put(c, p))
    }
    fn get_outcome_policy(
        &self,
        project: &str,
        name: &str,
        version: Option<u32>,
    ) -> Result<Option<lighttrack_core::OutcomePolicy>> {
        self.read_op(DbOp::ScoresRead, |c| {
            outcome_policies::get(c, project, name, version)
        })
    }
    fn list_outcome_policies(
        &self,
        scope: Scope<'_>,
    ) -> Result<Vec<lighttrack_core::OutcomePolicy>> {
        self.read_op(DbOp::ScoresRead, |c| {
            outcome_policies::list(c, scope.project())
        })
    }
    fn latest_outcome_calibration(
        &self,
        project: &str,
        rubric_id: Option<&str>,
        judge: &str,
        dimension: Option<&str>,
    ) -> Result<Option<CalibrationRecord>> {
        self.read_op(DbOp::ScoresRead, |c| {
            calibrations::latest(
                c,
                project,
                rubric_id,
                judge,
                dimension,
                calibrations::Measured::Outcome,
            )
        })
    }

    // --- failure modes (M34) ---
    fn insert_failure_taxonomy(&self, t: &lighttrack_core::FailureTaxonomy) -> Result<()> {
        self.with_op(DbOp::ScoresWrite, |c| failure_taxonomies::insert(c, t))
    }
    fn update_failure_taxonomy(&self, t: &lighttrack_core::FailureTaxonomy) -> Result<bool> {
        self.with_op(DbOp::ScoresWrite, |c| {
            failure_taxonomies::update_draft(c, t)
        })
    }
    fn freeze_failure_taxonomy(
        &self,
        scope: Scope<'_>,
        id: &str,
        at: Timestamp,
        by: &str,
    ) -> Result<bool> {
        self.with_op(DbOp::ScoresWrite, |c| {
            failure_taxonomies::freeze(c, scope.project(), id, at, by)
        })
    }
    fn get_failure_taxonomy(
        &self,
        scope: Scope<'_>,
        id: &str,
    ) -> Result<Option<lighttrack_core::FailureTaxonomy>> {
        self.read_op(DbOp::ScoresRead, |c| {
            failure_taxonomies::get(c, scope.project(), id)
        })
    }
    fn list_failure_taxonomies(
        &self,
        scope: Scope<'_>,
        status: Option<lighttrack_core::TaxonomyStatus>,
    ) -> Result<Vec<lighttrack_core::FailureTaxonomy>> {
        self.read_op(DbOp::ScoresRead, |c| {
            failure_taxonomies::list(c, scope.project(), status)
        })
    }
    fn upsert_trace_screens(
        &self,
        screens: &[lighttrack_core::TraceScreen],
    ) -> Result<Vec<String>> {
        self.with_op(DbOp::ScoresWrite, |c| trace_screens::upsert(c, screens))
    }
    fn list_trace_screens(
        &self,
        f: &crate::TraceScreenFilter,
    ) -> Result<Vec<lighttrack_core::TraceScreen>> {
        self.read_op(DbOp::ScoresRead, |c| trace_screens::list(c, f))
    }
    fn upsert_trace_annotations(
        &self,
        annotations: &[lighttrack_core::TraceAnnotation],
    ) -> Result<Vec<String>> {
        self.with_op(DbOp::ScoresWrite, |c| {
            trace_annotations::upsert(c, annotations)
        })
    }
    fn list_trace_annotations(
        &self,
        f: &crate::TraceAnnotationFilter,
    ) -> Result<Vec<lighttrack_core::TraceAnnotation>> {
        self.read_op(DbOp::ScoresRead, |c| trace_annotations::list(c, f))
    }
    fn tagged_traces(&self, project: &str, taxonomy_id: &str) -> Result<crate::TaggedTraces> {
        self.read_op(DbOp::ScoresRead, |c| {
            trace_annotations::tagged(c, project, taxonomy_id)
        })
    }
}

#[cfg(test)]
mod poison_tests {
    use super::*;

    /// One panic inside one store closure must not take the store down: the write-connection lock
    /// is recovered, and the next call answers.
    #[test]
    fn a_panic_inside_one_store_call_does_not_poison_every_later_one() {
        let store = SqliteStore::open_in_memory().expect("open");
        let boom = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            store.with(|_| -> () { panic!("a closure panicked while holding the connection") })
        }));
        assert!(
            boom.is_err(),
            "the panic propagated to the caller, as it should"
        );
        assert!(
            store.list_projects().is_ok(),
            "the store answers after the poisoned lock is recovered"
        );
    }
}
