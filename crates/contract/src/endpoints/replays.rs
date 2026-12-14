//! Traffic replays (track residue, M32): recorded requests re-answered by a candidate.
//!
//! "Replay" here is the product noun — production traffic replayed against a different
//! configuration — and not the idempotent-write rule the `replay` column on [`Endpoint`] names.
//! A replay is stored as two benchmark runs (a served arm and a candidate arm) under a benchmark
//! whose `target` carries the reserved `replay` key, so these three rows add no table: the write
//! registers the benchmark, the reads project the runs.

use crate::dsl::*;
use crate::types::*;
use Access::*;
use KeyScope::*;

pub(crate) const ENDPOINTS: &[Endpoint] = &[
    Endpoint {
        id: "start_replay",
        method: Method::Post,
        path: "/v1/replays",
        // `Key(Operate)` and NOT ground truth, for the reason `enqueue_benchmark` is: it starts a
        // measurement over answers production already gave and edits nothing that measurement is
        // read against. The runs themselves are recorded by whoever executes the replay, with a
        // key that may (`POST /v1/benchmark-runs` stays `Key(Manage)`).
        access: Key(Operate),
        mutating: true,
        // Two callers. `lt-runner replay` registers in `caller` mode and runs both arms itself;
        // an agent uses the MCP tool, which always sends `mode: "queue"` — it holds an operate
        // key and no key that could record a verdict, so a worker does the running.
        params: &[
            b("project_id", JsonTy::String, "the project whose traffic is replayed; forced to the key's own project for a project key"),
            br("name", JsonTy::String, "the replay's name — the use case or gateway route it is drawn from, or 'all' for every request. One replay benchmark exists per (project, name)."),
            b("candidate", JsonTy::String, "the configuration under test: 'provider/model[@effort]' (or, with the admin key only, an http(s) target URL). Required unless `aa`."),
            b("rubric_id", JsonTy::String, "the stored rubric the judge scores both arms under. Needed for a judge-scored replay; beside an outcome-scored one it adds the judge's reading."),
            b("judge_model", JsonTy::String, "the judge spec '[provider/]model[@effort]' recorded on the replay benchmark"),
            be("mode", &["caller", "queue"], "'caller' (default): the caller runs both arms and records the runs. 'queue': a `replay_run` job is enqueued for `lt-runner serve`, and the fields below say what it replays."),
            b("since", JsonTy::String, "queue mode, required: start of the window — `7d`, `36h`, `90m` back from when the worker runs it, or an RFC3339 timestamp"),
            b("until", JsonTy::String, "queue mode: end of the window (same forms; default now)"),
            b("served", JsonTy::String, "queue mode: only requests served by this 'provider/model'"),
            b("n", JsonTy::Integer, "queue mode: how many eligible requests to replay (default 100, max 1000) — one candidate call each, at most"),
            be("strategy", &["recent", "random", "stratified"], "queue mode: how the requests are drawn (default recent; stratified is by served target)"),
            be("score_by", &["auto", "outcome", "judge"], "queue mode: `auto` (default) scores by outcome reference when a policy with a reference covers every sampled request, else by the judge; `outcome` / `judge` name one"),
            b("policy", JsonTy::String, "queue mode: the outcome policy to score by, when the project has more than one with a reference"),
            b("system_prompt", JsonTy::String, "queue mode: text that replaces every request's own system prompt for the candidate"),
            b("aa", JsonTy::Boolean, "queue mode: replay the served configuration against itself and record its self-disagreement; later replays of this name and served target report it as `aa_floor`"),
            b("store_answers", JsonTy::Boolean, "queue mode: keep both arms' answer text on the report's flips (default true)"),
            b("max_cost_usd", JsonTy::Number, "queue mode: ceiling on what the candidate arm may spend generating, in US dollars; required when the caller is a project (operate) key, and never raises the worker's own --max-cost. The judge is not budgeted."),
        ],
        response: TypeRef::Untyped(
            "{ replay_id, served_run_id, benchmark_id, project_id, name, mode } — `replay_id` is \
             the id the candidate-arm run is recorded under, `served_run_id` the served arm's. In \
             queue mode also `job` (the enqueued `replay_run` Job) and `max_n`.",
        ),
        mcp: Some(McpTool {
            name: "start_replay",
            description: "Start a traffic replay (M32): recorded production requests of a use case, re-answered by a candidate configuration and scored against what was actually served. Non-blocking — a `replay_run` job is queued for `lt-runner serve`; the result names `replay_id`, and get_replay answers for it from then on (the job's standing while it is pending, the full report once recorded). Scored by outcome reference when the project's outcome policy covers the sampled requests (no judge involved), else by the rubric judge (`rubric_id`). `aa: true` replays the served configuration against itself to measure the self-disagreement floor. With an operate key `max_cost_usd` is required and bounds the candidate arm's generation spend; `n` (max 1000) bounds the number of calls; the candidate must be a model spec, not a URL. Nothing is written as an event.",
            read_only: false,
            args: &["project_id", "name", "candidate", "since", "until", "served", "n", "strategy", "score_by", "policy", "rubric_id", "system_prompt", "aa", "max_cost_usd"],
            ..McpTool::DEFAULT
        }),
        doc: "Register a traffic replay: find or create the project's replay benchmark for `name` (the only writer of the reserved `target.replay` key) and mint the ids its two runs are recorded under. `mode: \"queue\"` also enqueues the `replay_run` job that runs it; an operate key may call it and must then state `max_cost_usd`.",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "list_replays",
        method: Method::Get,
        path: "/v1/replays",
        access: Key(Read),
        params: &[
            q("project", ""),
            q("name", "only replays of this name (use case or route)"),
            qt("limit", JsonTy::Integer, "newest N (default 50, max 500)"),
        ],
        response: TypeRef::Untyped(
            "{ replays: [{ id, served_run_id, benchmark_id, name, started_at, finished_at, status, \
             n_cases, candidate, served_targets{}, scored_by, delta, p, transitions{}, \
             manifest_sha256, aa, aa_floor }] } — newest first; `id` is the candidate-arm run id.",
        ),
        mcp: Some(McpTool {
            name: "list_replays",
            description: "Traffic replays (M32), newest first: recorded production requests re-answered by a candidate configuration and scored against what was actually served. One row per replay with the candidate, the paired delta (candidate − served) and its p, the gross transitions (stable_pass, stable_fail, lost, gained, void) and the status. Read one in full with get_replay.",
            args: &["project", "name", "limit"],
            ..McpTool::DEFAULT
        }),
        cli: Some(&["replays", "list"]),
        render_kind: Some("list_replays"),
        doc: "Traffic replays of a project, newest first.",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "get_replay",
        method: Method::Get,
        path: "/v1/replays/{id}",
        access: Key(Read),
        params: &[
            pm("id", "replay", "replay id (its candidate-arm run id)"),
            q("project", ""),
        ],
        response: TypeRef::Untyped(
            "{ id, benchmark_id, project_id, name, started_at, finished_at, status, n_cases, \
             served: { run_id, mean_score, pass_rate }, candidate: { run_id, mean_score, \
             pass_rate, cost_usd }, replay: { arm, pair_run, window { since, until, name, \
             sampled, eligible, of, ineligible{}, scrubbed, strategy }, manifest_sha256, \
             manifest[], served { targets{}, calls }, candidate { target, calls, \
             system_prompt_sha256, cost_usd }, scored_by, policy, judge { model, rubric_id, trust, \
             label_source, calls, reused, identical }, paired { n, delta, z, p, mcnemar_p, \
             source }, transitions {}, flips { lost[], gained[] }, aa_floor { run_id, \
             disagreement, n }, aa, also { scored_by, policy, judge, paired, transitions, lost[], \
             gained[], status }, status, claim } } — or, for a replay queued and not yet \
             recorded, { id, project_id, name, status, pending: true, job { id, status, progress, \
             error }, replay: null }.",
        ),
        mcp: Some(McpTool {
            name: "get_replay",
            description: "One traffic replay (M32) in full: the window it drew from and why the rest of the traffic was ineligible, the pinned cohort (`manifest_sha256`), both arms, who scored it and how far that judge is trusted, the paired delta (candidate − served) with z and p, gross transitions, and the flips — each request whose verdict changed, by event id, with both answers. `served.calls` is 0 by construction: the served arm is what production already answered. `scored_by` is `outcome_reference` (both arms compared with what an outcome recorded as right; `policy` names the rule and no judge is involved) or `judge`; when both could score the cohort the other reading is under `also` and never decides `status`. `paired.mcnemar_p` is the exact test on the flips. `aa_floor` is how often the served configuration disagreed with itself in an A/A replay — null means not measured, never 0. A replay started with start_replay and not yet run answers with `pending: true` and the job's standing instead of a block. The delta is a fixed-set difference over the pinned cohort, not a claim about future traffic.",
            args: &["id", "project"],
            ..McpTool::DEFAULT
        }),
        cli: Some(&["replays", "show"]),
        render_kind: Some("get_replay"),
        doc: "One traffic replay: both arms and the `replay` report block.",
        ..Endpoint::DEFAULT
    },
];
