//! Command-line interface (clap).

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "lt-runner",
    version,
    about = "LightTrack scoring/benchmark worker"
)]
pub(crate) struct Cli {
    #[arg(long, env = "LIGHTTRACK_URL", default_value = "http://127.0.0.1:8787")]
    pub(crate) base: String,
    #[arg(long, env = "LIGHTTRACK_KEY")]
    pub(crate) key: Option<String>,
    /// Default judge spec `[provider/]model` for score/score-text (benchmarks use their own).
    ///
    /// A trailing `@<effort>` (low|medium|high|xhigh|max) sets the CLI reasoning effort, e.g.
    /// `opus@xhigh`. The judge is unbudgeted by design: a cheap judge discriminates poorly — on a
    /// 12-item golden set haiku separated good from bad by only 0.45 where opus@xhigh managed 0.63,
    /// and it failed a genuinely good answer. Trade down deliberately, not by default.
    #[arg(long, env = "LIGHTTRACK_JUDGE_MODEL", default_value = "opus@xhigh")]
    pub(crate) model: String,
    /// Path to the claude executable. On Windows the default auto-resolves the npm `claude.exe`
    /// (the `claude.cmd`/`.ps1` shims can't be invoked directly from a child process).
    #[arg(long, env = "LIGHTTRACK_CLAUDE_BIN", default_value = "claude")]
    pub(crate) claude_bin: String,
    /// Pass --bare to claude (cheap: skips ~40k token context load, but needs ANTHROPIC_API_KEY).
    #[arg(long)]
    pub(crate) bare: bool,
    /// The git checkout `agent` targets cut their throwaway worktrees from and read working-tree
    /// config from (docs/HARNESS_BENCH.md). Defaults to the checkout the runner is started in.
    #[arg(long, env = "LIGHTTRACK_AGENT_REPO")]
    pub(crate) agent_repo: Option<String>,
    /// Max concurrent judge/generation calls for `bench` / `compare` / `score` / `calibrate`. The
    /// judge is unbudgeted, so bounded parallelism just cuts wall-clock; `1` = fully sequential and
    /// byte-identical output. Defaults to 4.
    #[arg(long, default_value_t = 4)]
    pub(crate) jobs: usize,
    /// Pairwise cost guard: refuse to start a `bench --pairwise` round-robin whose game count exceeds
    /// this before a single (paid) call goes out. Round-robin is O(targets² · cases) games at TWO
    /// judge calls each, so cost jumps super-linearly in targets. The abort message prints the exact
    /// value to pass to proceed. Defaults to 500 games (~1000 judge calls).
    #[arg(long, default_value_t = 500)]
    pub(crate) max_games: usize,
    /// Compare cost guard, in US dollars, applied per run. Two things at once: a PRE-FLIGHT abort
    /// when the estimated matrix cost (targets × cases × gen-samples × judge-samples) exceeds it,
    /// before a single paid call goes out; and a LIVE ceiling that halts the run at a case boundary
    /// if the real spend reaches it — whatever ran is kept and reported as `partial`, never as a
    /// finished run. `0` disables both. Defaults to $25.
    #[arg(long, default_value_t = 25.0)]
    pub(crate) max_cost: f64,
    /// Run sandboxed `exec` rubric dimensions in this isolation runner
    /// (docs/BENCHMARK_FRAMEWORK.md §3d).
    ///
    /// Absent by default because `exec` is the one dimension kind that executes anything. With it
    /// absent, a rubric carrying an `exec` dimension is refused by name rather than judged with
    /// that dimension silently missing. Whichever runner is named is checked once, before the first
    /// case, rather than failing per case.
    ///
    /// `docker` is the local container runner: no account, no beta gate, `--network=none`, and a
    /// digest pin that stamps verdicts `exact`. `contree` is the remote VM-isolated one — stronger
    /// isolation for inputs that are not hand-authored, and it needs Sandboxes enabled on the
    /// Nebius project.
    #[arg(long, value_enum)]
    pub(crate) sandbox: Option<crate::sandbox::SandboxKind>,
    /// Path to the `docker` executable. Not assumed present: a missing binary is a named error on
    /// any run whose rubric needs one, never a silent skip.
    #[arg(long, env = "LIGHTTRACK_DOCKER_BIN", default_value = "docker")]
    pub(crate) docker_bin: String,
    /// Path to the `contree` executable. Same rule.
    #[arg(long, env = "LIGHTTRACK_CONTREE_BIN", default_value = "contree")]
    pub(crate) contree_bin: String,
    /// `contree` profile to use, so benchmark credentials can be kept apart from an operator's own.
    #[arg(long, env = "CONTREE_PROFILE")]
    pub(crate) contree_profile: Option<String>,
    #[command(subcommand)]
    pub(crate) cmd: Cmd,
}

#[derive(Subcommand)]
pub(crate) enum Cmd {
    /// Score recent events (those with both input and output) for a project. Skips events that
    /// already have a score, so it's safe to re-run; `--interval` turns it into an online loop.
    Score {
        /// Freeform judge criteria (use this OR --rubric-id).
        #[arg(long)]
        rubric: Option<String>,
        /// Structured rubric id to fetch from the API and judge per-dimension (use this OR --rubric).
        #[arg(long)]
        rubric_id: Option<String>,
        #[arg(long)]
        project: Option<String>,
        /// Only judge events carrying this `metadata.prompt` tag ("<name>@v<version>", M23).
        ///
        /// Judge calls cost money and a freshly-promoted version has minutes of traffic against
        /// production'''s days, so an unprioritized scorer spends its budget re-judging the version
        /// nobody is asking a question about. Point this at the canary and the online quality read
        /// (`GET /v1/quality/prompts`) accumulates evidence where a decision is pending.
        #[arg(long)]
        prompt_tag: Option<String>,
        #[arg(long, default_value_t = 10)]
        limit: usize,
        /// Run continuously, scoring newly-arrived (unscored) events every N seconds. 0 = one-shot.
        #[arg(long, default_value_t = 0)]
        interval: u64,
        /// Enqueue this work as a job and let a worker run it, instead of running it here.
        ///
        /// The same cycle either way — the queue adds a lease, a heartbeat, cancellation, retry
        /// accounting and a record that it ran. Recurrence belongs in a stored schedule
        /// (`POST /v1/projects/:id/schedules`); this is the one-shot equivalent.
        #[arg(long)]
        via_queue: bool,
    },
    /// Score an ad-hoc input/output pair (not tied to a stored event).
    ScoreText {
        /// Freeform judge criteria (use this OR --rubric-id).
        #[arg(long)]
        rubric: Option<String>,
        /// Structured rubric id to fetch from the API and judge per-dimension (use this OR --rubric).
        #[arg(long)]
        rubric_id: Option<String>,
        #[arg(long)]
        input: String,
        #[arg(long)]
        output: String,
        #[arg(long)]
        project: String,
    },
    /// Auto-score whole traces: sample recently-completed traces for a project, judge each one's
    /// root exchange, and post a whole-trace score. Idempotent — a trace already scored for this
    /// rubric is never re-judged, so repeated runs never double-score. `--interval` runs it as a
    /// daemon; `--once` runs a single cycle (for OS cron / Cloud Scheduler).
    ScoreTraces {
        #[arg(long)]
        project: String,
        /// Freeform judge criteria (use this OR --rubric-id).
        #[arg(long)]
        rubric: Option<String>,
        /// Structured rubric id to fetch from the API and judge per-dimension (use this OR --rubric).
        #[arg(long)]
        rubric_id: Option<String>,
        /// Sample rate: judge ~1 of every N settled traces, chosen by a stable hash of the trace id
        /// (order-independent, so the same ~1/N subset is picked each cycle). 1 = every trace.
        #[arg(long, default_value_t = 1)]
        sample_every: usize,
        /// Always judge error traces, regardless of the sample rate.
        #[arg(long)]
        errors_always: bool,
        /// A trace counts as "completed" once its newest event is older than this many seconds — the
        /// settle window (traces carry no explicit completion marker).
        #[arg(long, default_value_t = 120)]
        settle_secs: i64,
        /// Max settled traces to consider per cycle (walked newest-first via keyset pages).
        #[arg(long, default_value_t = 100)]
        limit: usize,
        /// Judge spec `[provider/]model` override for this run (else the global --model).
        #[arg(long)]
        judge: Option<String>,
        /// Run continuously, scoring newly-settled traces every N seconds. 0 = one-shot.
        #[arg(long, default_value_t = 0)]
        interval: u64,
        /// Run a single cycle and exit (for an external scheduler). Overrides --interval.
        #[arg(long)]
        once: bool,
        /// Enqueue this work as a job and let a worker run it, instead of running it here.
        ///
        /// The same cycle either way — the queue adds a lease, a heartbeat, cancellation, retry
        /// accounting and a record that it ran. Recurrence belongs in a stored schedule
        /// (`POST /v1/projects/:id/schedules`); this is the one-shot equivalent.
        #[arg(long)]
        via_queue: bool,
    },
    /// Run a stored benchmark: judge each case, aggregate a scorecard, record a run.
    ///
    /// `--spec <file.yml>` instead defines the benchmark in a file (project, rubric, targets, cases)
    /// and upserts it through the API before running it — the shape a CI gate checks in.
    #[command(group(clap::ArgGroup::new("source").required(true).args(["benchmark", "spec"])))]
    Bench {
        #[arg(long)]
        benchmark: Option<String>,
        /// A YAML benchmark spec; paths inside it resolve relative to the spec file's directory.
        #[arg(long)]
        spec: Option<String>,
        /// Seed a fresh benchmark's history from this baseline file before running, so the verdict
        /// is a paired test against it. Used only when the file was recorded for this exact spec.
        #[arg(long, requires = "spec")]
        baseline: Option<String>,
        /// After a finished, non-partial run, write its per-target runs as a baseline file.
        #[arg(long, requires = "spec")]
        write_baseline: Option<String>,
        /// Write the gate report (JSON, `lighttrack-gate-report/1`) here, on every gate outcome.
        #[arg(long)]
        report: Option<String>,
        /// Write the gate report as Markdown (a PR comment body) here, on every gate outcome.
        #[arg(long)]
        report_md: Option<String>,
        /// Project to upsert the spec's benchmark into (overrides the spec's `project`).
        #[arg(long, requires = "spec")]
        project: Option<String>,
        /// Judge self-consistency: judge each candidate this many times and average (rubric mode).
        #[arg(long, default_value_t = 1)]
        samples: u32,
        /// Generation self-consistency (compare mode): generate this many candidates per case and
        /// average their scores, to average out generation variance.
        #[arg(long, default_value_t = 1)]
        gen_samples: u32,
        /// Judge this many cases per provider call instead of one (rubric mode). Amortizes the
        /// per-call context — the bulk of a judge run's tokens — across the batch.
        ///
        /// This is a METHODOLOGY change, not just a speed knob: a judge that sees N cases at once
        /// may anchor on them, so batched scores are not interchangeable with unbatched ones and
        /// every verdict records the batch size it was produced under. Measure the effect on your
        /// own rubric with `calibrate --compare-batch` before trusting it, and do not compare a
        /// batched run against an unbatched baseline. Default 1 (each case judged alone).
        #[arg(long, default_value_t = 1)]
        batch: usize,
        /// Add an LLM-generated recommendations/"healing" paragraph to the report (rubric mode).
        #[arg(long)]
        heal: bool,
        /// CI gate: exit non-zero on a regressed verdict (code 3) or no baseline (code 4), so a
        /// pipeline step fails the build. Without this flag the exit code is unchanged (0 on success).
        #[arg(long)]
        gate: bool,
        /// Compare mode only: also run order-debiased round-robin A-vs-B pairwise judging across the
        /// targets and print a win/loss/tie matrix + win-rate ranking (alongside the per-target table).
        #[arg(long)]
        pairwise: bool,
        /// Targeted re-run: run only these cases — 1-based indexes, or case ids, comma-separated
        /// (`--cases 3,7`). The cheap second look at a red gate, and never a verdict: the run is
        /// recorded `partial` (`partial_reason: "cases"`), `--gate` answers exit 4, and it is never
        /// used as a baseline. Run the whole benchmark to get a verdict.
        #[arg(long, conflicts_with_all = ["pairwise", "batch", "write_baseline"])]
        cases: Option<String>,
        /// Do not keep the answer each case was judged on. By default compare mode stores every
        /// generated answer on its score (`detail.candidate`, capped at 8192 chars) so a reader can
        /// see what the target said; use this when answers must not leave the machine that made them.
        #[arg(long)]
        no_store_answers: bool,
        /// Print what the run would do and stop: per target, the generation and judge calls, the
        /// estimated cost, and the smallest drop its verdict could detect, predicted from the
        /// spread of the run it would pair against. Calls no provider, writes no run, creates
        /// nothing (a spec is looked up, not upserted; `--baseline` is read, not seeded), exits 0.
        #[arg(
            long,
            conflicts_with_all = ["gate", "write_baseline", "report", "report_md", "pairwise", "heal"]
        )]
        plan: bool,
    },
    /// Build a dataset by sampling real events and anonymizing them.
    Dataset {
        #[command(subcommand)]
        action: DatasetCmd,
    },
    /// Sync revenue from a billing provider (Stripe) into LightTrack, for profit tracking.
    Billing {
        #[command(subcommand)]
        action: BillingCmd,
    },
    /// Judge Forge, model candidates: re-judge a label split's train half with another judge and
    /// let the API score it against labels this command never sees.
    ///
    /// Reads `GET /v1/label-splits/{id}/items` (each case and its stored answer; no label, no
    /// stock verdict), judges every answer with `--judge` under the split's rubric, and posts one
    /// verdict per item to `POST /v1/judge-trials`. Prints the candidate's κ beside the stock
    /// judge's on the same items. Certifies nothing, and a judge model is never read on the sealed
    /// half. The judge is called directly and is unbudgeted.
    JudgeForge {
        /// The label split (`lt judges forge` prints its id).
        #[arg(long)]
        split: String,
        /// The candidate judge, `[provider/]model[@effort]`.
        #[arg(long)]
        judge: String,
        /// The split's project (needed with an admin key).
        #[arg(long)]
        project: Option<String>,
        /// Judge each answer this many times and average.
        #[arg(long, default_value_t = 1)]
        samples: u32,
    },
    /// Measure judge↔human agreement on a labeled set (Cohen's κ, correlation) to validate a rubric.
    Calibrate {
        /// JSONL (one object per line) or JSON-array file of {input, output, human_score, ...}.
        ///
        /// The file path is now an *import* route rather than the only one: a set on one machine's
        /// disk cannot be listed, re-used by a second calibration or attributed to whoever graded
        /// it. Prefer `--dataset`; `lt-runner labels import <file>` moves an existing file across.
        #[arg(long)]
        file: Option<String>,
        /// Stored dataset to calibrate against: its items paired with the human labels on them.
        /// Use this OR --file.
        #[arg(long)]
        dataset: Option<String>,
        /// Freeform criteria text for the judge (use this OR --rubric-id).
        #[arg(long)]
        rubric: Option<String>,
        /// Structured rubric id to fetch from the API and judge per-dimension (use this OR --rubric).
        #[arg(long)]
        rubric_id: Option<String>,
        /// Pass/fail cutoff for binarizing scores (drives κ + agreement rate).
        #[arg(long, default_value_t = 0.7)]
        threshold: f64,
        /// Minimum Cohen's κ for the rubric to be considered "trusted".
        #[arg(long, default_value_t = 0.6)]
        kappa_bar: f64,
        /// Self-consistency: judge each item this many times and average (rubric mode).
        #[arg(long, default_value_t = 1)]
        samples: u32,
        /// Repeatability floor: judge every item N times (2..=10), independently and unchanged, and
        /// report how many items' pass/fail verdict flipped between runs - overall and per rubric
        /// dimension. κ is still computed from the FIRST run, so it matches a run without --repeat;
        /// the flip rate is the noise floor any κ difference must clear. Multiplies judge calls by
        /// N. Not with --samples > 1 (averaged draws are a different instrument), --compare-batch,
        /// --watch or --via-queue.
        #[arg(long, value_parser = clap::value_parser!(u32).range(2..=10))]
        repeat: Option<u32>,
        /// Measure what batched judging does to THIS rubric: judge every item both singly and in
        /// batches of N, then report the paired difference. Requires --rubric-id.
        ///
        /// Run this before trusting `bench --batch`. Batching amortizes the per-call context but
        /// lets the judge see several cases at once, and whether that shifts your scores depends on
        /// your rubric and judge model — so it is measured, not assumed.
        #[arg(long)]
        compare_batch: Option<usize>,
        /// Optional path to write the full JSON report.
        #[arg(long)]
        report: Option<String>,
        /// Drift sentinel: re-judge the golden set on a schedule, persist κ history via /v1/scores
        /// under `lt:calibration:<judge>`, and alert on trust degradation. Daemon unless `--once`.
        #[arg(long)]
        watch: bool,
        /// Run a single watch cycle and exit (for cron / Cloud Scheduler); implies `--watch`. Exits
        /// non-zero when the cycle ends untrusted (κ < --kappa-bar).
        #[arg(long)]
        once: bool,
        /// Seconds between watch cycles (daemon mode).
        #[arg(long, default_value_t = 3600)]
        interval: u64,
        /// Watch mode: warn when κ falls by more than this vs the previous run, even if still trusted.
        #[arg(long, default_value_t = 0.15)]
        drift_threshold: f64,
        /// Watch mode: project id to attach the persisted calibration scores to (else derived from
        /// the API key). Also scopes the history read used for drift detection.
        #[arg(long)]
        project: Option<String>,
        /// Enqueue this work as a job and let a worker run it, instead of running it here.
        ///
        /// The same cycle either way — the queue adds a lease, a heartbeat, cancellation, retry
        /// accounting and a record that it ran. Recurrence belongs in a stored schedule
        /// (`POST /v1/projects/:id/schedules`); this is the one-shot equivalent.
        #[arg(long)]
        via_queue: bool,
    },
    /// Human verdicts: the ground truth a judge is calibrated against.
    Labels {
        #[command(subcommand)]
        action: LabelsCmd,
    },
    /// Periodically sample live events into frozen datasets (online sampling). Daemon by default;
    /// `--once` runs a single cycle (for OS cron / Cloud Scheduler / a systemd timer).
    Schedule {
        #[arg(long)]
        project: String,
        /// Seconds between sampling cycles (daemon mode).
        #[arg(long, default_value_t = 3600)]
        interval: u64,
        /// Run a single cycle and exit (for an external scheduler).
        #[arg(long)]
        once: bool,
        /// Events to sample per cycle (most recent).
        #[arg(long, default_value_t = 50)]
        n: usize,
        /// Dataset name prefix; each cycle creates `<prefix>-<short id of the newest sampled event>`
        /// — the watermark that makes a repeated cycle over the same window a no-op.
        #[arg(long, default_value = "online")]
        name_prefix: String,
        /// Add an LLM (claude -p) anonymization pass for names/free-text PII the regex misses.
        #[arg(long)]
        llm_scrub: bool,
        /// Enqueue this work as a job and let a worker run it, instead of running it here.
        ///
        /// The same cycle either way — the queue adds a lease, a heartbeat, cancellation, retry
        /// accounting and a record that it ran. Recurrence belongs in a stored schedule
        /// (`POST /v1/projects/:id/schedules`); this is the one-shot equivalent.
        #[arg(long)]
        via_queue: bool,
    },
    /// Run as a worker: poll the job queue and execute jobs of every declared kind.
    Serve {
        /// Process at most one cycle (claim+run one job, or exit if none) and stop.
        #[arg(long)]
        once: bool,
        /// Seconds to wait between polls when the queue is empty.
        #[arg(long, default_value_t = 5)]
        interval: u64,
        /// Lease TTL: reclaim a job whose holder has not proved it is alive for this many seconds.
        ///
        /// This is **detection latency**, not job duration. It used to be 600 — sized to outlast the
        /// slowest benchmark, which meant a killed worker's job was untouchable for ten minutes.
        /// Now the holder renews on a timer (`--lease-renew-secs`), so a run may take hours while
        /// this stays small.
        #[arg(long, default_value_t = 120)]
        stale_secs: i64,
        /// Heartbeat cadence: renew the lease this often while a job runs. Default `0` = a third of
        /// `--stale-secs`, the conventional fraction: missing one or two renewals (a GC pause, a
        /// transient API error) must not forfeit a live worker's job, or every hiccup becomes a
        /// spurious takeover.
        #[arg(long, default_value_t = 0)]
        lease_renew_secs: u64,
        /// Job kinds this worker will claim, comma-separated
        /// (`bench_run,score_events,score_traces,dataset_sample,calibrate`). Default: all.
        ///
        /// A capability declaration, not a filter for convenience: the API applies it INSIDE the
        /// atomic claim, so a worker without a Claude install (or without a provider key) stops
        /// taking jobs it would only fail — which used to strand them off the queue under a lease
        /// while a capable worker idled beside them.
        #[arg(long, value_delimiter = ',')]
        kinds: Vec<String>,
        /// Model providers this worker holds credentials for. Default: derived from the API keys
        /// present in the environment.
        #[arg(long, value_delimiter = ',')]
        providers: Vec<String>,
    },
    /// Work on a spec file without running it. Residue (M32): `propose`, `apply` and `explain`
    /// review its case list from evidence. mcp-forge: `check` proves its checks catch real
    /// mistakes, and `admit` proves a regression case catches the failure it names.
    Spec {
        #[command(subcommand)]
        action: SpecCmd,
    },
    /// One budgeted try over a spec's dev cases (never its `holdout: true` cases), for an agent
    /// tuning tool descriptions: runs locally, appends to `.lighttrack/attempts/<spec>.jsonl`, and
    /// prints a compact verdict. A try claims `improved` only when significant at ALPHA/attempts
    /// within the spec's `attempts` budget; it never writes to the API.
    Try {
        #[arg(long)]
        spec: String,
        /// Run only the target with this label (default: every target).
        #[arg(long)]
        target: Option<String>,
        /// Print only the verdict JSON.
        #[arg(long)]
        json: bool,
        /// The ledger file (default `.lighttrack/attempts/<spec-name>.jsonl`).
        #[arg(long)]
        ledger: Option<String>,
    },
    /// Replay recorded traffic against a candidate and score both arms the same way.
    ///
    /// The served arm is what production already answered (no generation calls); the candidate
    /// arm asks `--candidate` each recorded request again, directly through the engine. Nothing is
    /// written as an event. The global `--model` is the judge and the global `--max-cost` is the
    /// ceiling on what the candidate arm may spend. Needs the admin key: registering, recording
    /// verdicts and recording runs are three scopes no project key holds together.
    Replay {
        /// The project whose traffic is replayed.
        #[arg(long)]
        project: String,
        /// Start of the window: `7d`, `36h`, `90m` back from now, or an RFC3339 timestamp.
        #[arg(long)]
        since: String,
        /// End of the window (same forms). Defaults to now.
        #[arg(long)]
        until: Option<String>,
        /// Only events with this name — a use case or a gateway route. Also the replay's name;
        /// without it the replay is filed under `all`.
        #[arg(long)]
        name: Option<String>,
        /// Only events served by this `provider/model`.
        #[arg(long)]
        served: Option<String>,
        /// The configuration under test: `provider/model[@effort]`, or an http(s) target URL.
        /// Required unless `--aa`.
        #[arg(long)]
        candidate: Option<String>,
        /// Replace every request's own system prompt with this file's contents.
        #[arg(long)]
        system_prompt_file: Option<String>,
        /// How many eligible events to replay.
        #[arg(long, default_value_t = 100)]
        n: usize,
        /// How to draw them: `recent` | `random` | `stratified` (by served target).
        #[arg(long, default_value = "recent")]
        strategy: String,
        /// How both arms are scored: `auto` | `outcome` | `judge`. `auto` takes the outcome
        /// reference when a policy with a reference covers every sampled request, else the judge.
        #[arg(long, default_value = "auto")]
        score_by: String,
        /// The stored rubric both arms are judged under. With an outcome-scored replay it adds
        /// the judge's reading beside the verdict.
        #[arg(long)]
        rubric: Option<String>,
        /// Write the replay (the `GET /v1/replays/{id}` body) here as JSON.
        #[arg(long)]
        report: Option<String>,
        /// Write the Markdown view here.
        #[arg(long)]
        report_md: Option<String>,
        /// Do not keep either arm's answer text on the report's flips or the candidate's scores.
        #[arg(long)]
        no_store_answers: bool,
        /// The outcome policy to score by, when the project has more than one with a reference.
        #[arg(long)]
        policy: Option<String>,
        /// Replay the served configuration against itself and record how often it disagrees with
        /// its own answers. Later replays of this name and served target print it as `aa_floor`.
        #[arg(long)]
        aa: bool,
        /// Exit by the verdict, as `bench --gate` does: 0 passed, 3 regressed, 4 unverified.
        #[arg(long)]
        gate: bool,
    },
    /// Failure modes: `propose` names the ways this project's traces go wrong, `tag` marks which
    /// traces show them (M34, docs/FAILURE_MODES.md).
    Failures {
        #[command(subcommand)]
        action: FailuresCmd,
    },
}

#[derive(Subcommand)]
pub(crate) enum LabelsCmd {
    /// Write a labelled file into the ledger through the API — the migration path off files.
    ///
    /// Accepts the same shape a calibration file already has (`human_score`, `note`) plus a
    /// `subject` (`event:<id>` / `dataset_item:<id>` / `score:<id>`), so an existing golden file
    /// becomes importable by adding one field rather than being rewritten.
    Import {
        /// JSONL or JSON-array file of label rows.
        #[arg(long)]
        file: String,
        /// Project to attach the labels to (else derived from the API key).
        #[arg(long)]
        project: Option<String>,
        /// Who graded these, when a row does not say. Defaults to `import:<file>` — an
        /// unattributable verdict is the one thing the ledger refuses.
        #[arg(long)]
        labeler: Option<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum DatasetCmd {
    /// Sample N recent events for a project, scrub PII, and freeze a new dataset.
    Build {
        #[arg(long)]
        project: String,
        #[arg(long)]
        name: String,
        #[arg(long, default_value_t = 50)]
        n: usize,
        /// Add an LLM (claude -p) anonymization pass for names/free-text PII the regex misses.
        #[arg(long)]
        llm_scrub: bool,
        /// How to choose the cases: `recent` (default) | `random` | `stratified` | `errors`.
        ///
        /// Anything but `recent` runs the sampling on the SERVER (M24) — a stratified quota and a
        /// uniform draw are statements about the matched population, which a client that has
        /// already fetched a page cannot make. `--llm-scrub` keeps the client-side path, because
        /// the LLM anonymization pass is a paid model call the server does not make.
        #[arg(long, default_value = "recent")]
        strategy: String,
        /// Where the cases come from: `events` (default) | `scores`.
        #[arg(long, default_value = "events")]
        from: String,
        /// With `--from scores`: only mine verdicts scoring below this (0..1) — the failure-mining
        /// question. Implies `--strategy errors` when no strategy was given.
        #[arg(long)]
        below: Option<f64>,
        /// Collapse cases whose normalised input is already in the set.
        #[arg(long)]
        dedupe: bool,
    },
    /// Mine stored rows into a dataset by name, forking its newest version if that one is frozen.
    ///
    /// The recurring half of `build`: `build` makes a corpus, `import` grows one across versions.
    Import {
        #[arg(long)]
        project: String,
        /// The dataset NAME (not id) — the key a version history is walked by.
        #[arg(long)]
        name: String,
        #[arg(long, default_value_t = 50)]
        n: usize,
        #[arg(long, default_value = "recent")]
        strategy: String,
        #[arg(long, default_value = "events")]
        from: String,
        #[arg(long)]
        below: Option<f64>,
        #[arg(long)]
        dedupe: bool,
        /// Freeze the version after importing, making it a comparable pin for a benchmark run.
        #[arg(long)]
        freeze: bool,
    },
    /// List every version of a dataset name, newest first.
    Versions {
        #[arg(long)]
        project: String,
        #[arg(long)]
        name: String,
    },
    /// Fork a dataset into the next version of its name: items and their labels copied, unfrozen.
    Fork {
        /// The dataset ID to fork (the frozen version you want to extend).
        #[arg(long)]
        id: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum BillingCmd {
    /// Pull paid invoices since a cutoff and post them as revenue (needs `STRIPE_API_KEY`).
    Sync {
        #[arg(long, default_value = "stripe")]
        provider: String,
        #[arg(long)]
        project: String,
        /// Look back this many days.
        #[arg(long, default_value_t = 30)]
        days: i64,
    },
}

// Track residue (M32): appended as one block.
#[derive(Subcommand)]
pub(crate) enum SpecCmd {
    /// Write a proposal file: which cases to add, which to retire, and which to keep because a
    /// label contradicts the judge on them. Never edits the benchmark or a spec — the file is for
    /// a person to review, and holds event ids and hashes, never traffic text.
    ///
    /// A case every target passed in every folded run is `saturated`: it costs a call per target
    /// per run and separates nothing, so it is proposed for retirement — unless a human or outcome
    /// label disagrees with the judge's verdict on it, in which case it is kept and says why. A
    /// served answer the judge passed and an outcome failed becomes a case to add, with a proof
    /// that the answer fails it.
    Propose {
        /// The benchmark ID whose history is mined.
        #[arg(long)]
        benchmark: Option<String>,
        /// A spec file instead: the newest benchmark it was upserted as is the one mined.
        #[arg(long)]
        spec: Option<String>,
        /// Fold the newest N comparable runs per target (1-50).
        #[arg(long, default_value_t = 5)]
        runs: u32,
        /// Evidence to mine, comma-separated: `stats` (retire/keep from per-case statistics),
        /// `outcomes` (judge passed, outcome failed), `replays` (events a replay lost),
        /// `regression` (the benchmark's regression dataset).
        #[arg(long, default_value = "stats,outcomes,replays,regression")]
        from: String,
        /// The bar a judge's value is cut at when it is compared with an outcome. Defaults to the
        /// threshold of the rubric those verdicts were given under.
        #[arg(long)]
        threshold: Option<f64>,
        /// Where to write the proposal. Defaults to `evals/<benchmark name>.proposal.json`.
        #[arg(long)]
        out: Option<String>,
        /// Also write a Markdown review copy here.
        #[arg(long)]
        md: Option<String>,
    },
    /// Edit a spec's case list from a reviewed proposal: append its `add` entries, remove its
    /// `retire` entries. Writes the spec (or its `cases_file`) and nothing on the server.
    ///
    /// An added case names its event and hash and carries no text, so it only runs against a
    /// server that holds the event. Applying changes the spec's digest: the next gated run has no
    /// baseline and exits 4 until a new one is written.
    Apply {
        /// The proposal file (`lighttrack-spec-proposal/1`).
        proposal: String,
        /// The spec whose case list is edited.
        #[arg(long)]
        spec: String,
        /// Fetch each added case's input, scrub it, and write the text into the spec — for a
        /// repository that may hold it. Without it the spec gets ids and hashes only.
        #[arg(long)]
        inline: bool,
    },
    /// One case's story: its class over past runs, each target's record, what mined it, its proof.
    Explain {
        /// The case: its `id`, or its 1-based position in the benchmark's case list.
        case: String,
        /// The benchmark the case belongs to.
        #[arg(long)]
        benchmark: String,
        /// Fold the newest N comparable runs per target (1-50).
        #[arg(long, default_value_t = 5)]
        runs: u32,
        /// The proposal that mined the case. Defaults to `evals/<benchmark name>.proposal.json`
        /// when that file exists.
        #[arg(long)]
        proposal: Option<String>,
    },
    /// Mutation-test a spec with zero model calls: build each case's known-good answer from its
    /// constraints, break it one way at a time, and count which mistakes the deterministic rubric
    /// catches. Exit 0 when every operator reaches `mutants.must_kill`, 4 (unverified) when one is
    /// blind, 1 when a case cannot be satisfied as written.
    ///
    /// With `--from-run`, the answers that run passed are broken the same way, beside the
    /// synthesised ones. A case with `fixes` must also have been admitted (`spec admit`), or the
    /// check exits 4.
    Check {
        #[arg(long)]
        spec: String,
        /// Also break the passing answers this run stored on the server (repeatable). Reads the
        /// API, never a model. Exit 4 when the run has no answer that still passes the spec.
        #[arg(long, value_name = "RUN_ID")]
        from_run: Vec<String>,
        /// The ledger admissions are read from (default `.lighttrack/attempts/<spec-name>.jsonl`).
        #[arg(long)]
        ledger: Option<String>,
        /// Write the `lighttrack-spec-check/1` report (its `mutation` block) here.
        #[arg(long)]
        report: Option<String>,
    },
    /// Prove a case added because a tool failed in production: every answer must fail with the
    /// catalog that had the failure and pass with the spec's current one. Both sides are recorded
    /// in the attempt ledger, whatever the verdict. Exit 0 when the case is admitted, 4 when not.
    ///
    /// Calls the spec's tool-bearing targets 2 x `--samples` times each, so their provider keys
    /// must be set. Never writes to the API.
    Admit {
        #[arg(long)]
        spec: String,
        /// The case's `id`.
        #[arg(long)]
        case: String,
        /// The tool catalog as it was when the tool failed (`git show <sha>:evals/mcp/tools.json`).
        #[arg(long)]
        before: String,
        /// Prove it on the target with this label only (default: every target with a `tools_file`).
        #[arg(long)]
        target: Option<String>,
        /// Answers asked for on each side. All of them must agree.
        #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..=20))]
        samples: u32,
        /// The ledger file (default `.lighttrack/attempts/<spec-name>.jsonl`).
        #[arg(long)]
        ledger: Option<String>,
    },
    /// Ask whether each case is a fair question (M34): run it several times on the model under test
    /// and on a stronger reference, and report `fair`, `too_easy`, `out_of_reach` (the reference
    /// passes, the target does not), `suspect` (the reference fails too: broken, or beyond both) or
    /// `unmeasured`. Reports only: never edits the spec, drops a case or writes a `difficulty`.
    ///
    /// Makes 2 x `--trials` calls per case, plus as many judge calls when the rubric has a
    /// model-judged dimension, under the global `--max-cost`. `--from-trials` reads trials already
    /// run instead and calls nothing.
    ///
    /// Exit 0: the report was written and every case has a verdict. Exit 4: the report was written
    /// and is `partial`, because a case is `unmeasured` (the ceiling was hit, a trial crashed, or
    /// the file holds too few). Exit 1: nothing was measured (a bad band, spec or file, or an
    /// estimate over `--max-cost`).
    Fairness {
        #[arg(
            long,
            required_unless_present = "from_trials",
            conflicts_with = "from_trials"
        )]
        spec: Option<String>,
        /// The label of the spec target under test.
        #[arg(
            long,
            required_unless_present = "from_trials",
            conflicts_with = "from_trials"
        )]
        target: Option<String>,
        /// The label of the stronger spec target that shows whether the case can be answered.
        #[arg(
            long,
            required_unless_present = "from_trials",
            conflicts_with = "from_trials"
        )]
        reference: Option<String>,
        /// Times each model is asked each case. The two bands below are counts out of this number,
        /// so changing it means restating them.
        #[arg(long, default_value_t = 8, value_parser = clap::value_parser!(u32).range(1..=100))]
        trials: u32,
        /// Target passes a fair case has, as MIN-MAX.
        #[arg(long, default_value = "1-5", value_parser = crate::spec::fairness::parse_band)]
        target_band: (u32, u32),
        /// Reference passes needed to believe the case can be answered.
        #[arg(long, default_value_t = 6)]
        reference_min: u32,
        /// Only this case: its `id` or 1-based position (with `--from-trials`, its name in the
        /// file). Repeatable.
        #[arg(long, value_name = "ID")]
        case: Vec<String>,
        /// Read trials from this JSONL file, one `{"case", "side": "target"|"reference", "pass"}`
        /// per line. Leave a crashed trial out: it is not a failure.
        #[arg(long, value_name = "FILE")]
        from_trials: Option<String>,
        /// Write the `lighttrack-spec-fairness/1` report here.
        #[arg(long)]
        report: Option<String>,
        /// Print the calls and the estimated cost, and make none.
        #[arg(long, conflicts_with_all = ["from_trials", "report"])]
        plan: bool,
    },
}

// Whole-trace judging and failure modes (M34).
#[derive(Subcommand)]
pub(crate) enum FailuresCmd {
    /// Read traces with no list in hand, name what goes wrong in them, and post the names as a
    /// DRAFT. Never freezes, and never replaces a list already frozen: it becomes the next version
    /// of its name.
    ///
    /// Reads traces that errored or failed a verdict, plus a random share, and stops once further
    /// traces add no new mode. Every answer is saved under `.lighttrack/failures/`, so an
    /// interrupted run goes on from where it stopped when the same command is run again.
    Propose {
        #[arg(long)]
        project: String,
        /// The list's name. Posting under a name in use makes its next version.
        #[arg(long)]
        name: String,
        /// Read at most this many traces.
        #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u32).range(1..=2000))]
        max_traces: u32,
        /// How much of --max-traces is drawn at random from all settled traces, 0 to 1. The only
        /// way a failure nobody flagged gets on the list.
        #[arg(long, default_value_t = 0.3, value_parser = parse_share)]
        random_share: f64,
        /// Stop after this many traces in a row add no new mode.
        #[arg(long, default_value_t = 15, value_parser = clap::value_parser!(u32).range(1..))]
        saturate_after: u32,
        /// The model that reads and names, `[provider/]model[@effort]` (default: the global --model).
        #[arg(long)]
        model: Option<String>,
        /// Read these traces instead of the API's: one `{"trace_id", "text"}` JSON object a line.
        /// Runs with no API, so the draft goes to --out only.
        #[arg(long, requires = "out")]
        from_file: Option<String>,
        /// Also write the draft here as JSON.
        #[arg(long)]
        out: Option<String>,
        /// Print how many traces would be read and what that would cost, then stop.
        #[arg(long)]
        plan: bool,
    },
    /// Mark which modes of one FROZEN list each settled trace shows, or that it failed in a way
    /// none of them names, or that nothing went wrong. A trace already tagged with this list, and
    /// unchanged since, is skipped.
    Tag {
        #[arg(long)]
        project: String,
        /// The list's id (default: the project's newest frozen one).
        #[arg(long, conflicts_with = "taxonomy_file")]
        taxonomy: Option<String>,
        /// The model that tags, `[provider/]model[@effort]`. One call a trace, so the default is a
        /// cheap model and the global --model, an expensive judge, is not used here.
        #[arg(long, default_value = "haiku")]
        model: String,
        /// Tag at most this many traces in this run.
        #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u32).range(1..))]
        limit: u32,
        /// Tag these traces with no API: one `{"trace_id", "text"}` JSON object a line.
        #[arg(long, requires_all = ["taxonomy_file", "out"])]
        from_file: Option<String>,
        /// The frozen list as a JSON file, for --from-file.
        #[arg(long, requires = "from_file")]
        taxonomy_file: Option<String>,
        /// Where --from-file appends its annotations, one JSON object a line.
        #[arg(long, requires = "from_file")]
        out: Option<String>,
        /// Print how many traces would be tagged and what that would cost, then stop.
        #[arg(long)]
        plan: bool,
    },
}

fn parse_share(s: &str) -> Result<f64, String> {
    s.parse::<f64>()
        .ok()
        .filter(|f| (0.0..=1.0).contains(f))
        .ok_or_else(|| "expected a number from 0 to 1".to_string())
}
