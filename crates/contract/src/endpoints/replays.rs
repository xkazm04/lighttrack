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
        // `lt-runner replay` is the caller: it registers here, then runs both arms itself. The
        // agent-facing door (the MCP `start_replay` tool, `mode: "queue"`) lands with the replay
        // job; until then this is a door only the runner walks through.
        machine: true,
        params: &[
            b("project_id", JsonTy::String, "the project whose traffic is replayed; forced to the key's own project for a project key"),
            br("name", JsonTy::String, "the replay's name — the use case or gateway route it is drawn from, or 'all'. One replay benchmark exists per (project, name)."),
            br("candidate", JsonTy::String, "the configuration under test: 'provider/model[@effort]' or an http(s) target URL"),
            b("rubric_id", JsonTy::String, "the stored rubric a judge-scored replay is scored under"),
            b("judge_model", JsonTy::String, "the judge spec '[provider/]model[@effort]' recorded on the replay benchmark"),
            b("mode", JsonTy::String, "'caller' (default): the caller runs both arms and records the runs. No other mode exists yet."),
        ],
        response: TypeRef::Untyped(
            "{ replay_id, served_run_id, benchmark_id, project_id, name, mode } — `replay_id` is \
             the id the candidate-arm run must be recorded under, `served_run_id` the served arm's.",
        ),
        doc: "Register a traffic replay: find or create the project's replay benchmark for `name` (the only writer of the reserved `target.replay` key) and mint the ids its two runs are recorded under.",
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
             manifest_sha256 }] } — newest first; `id` is the candidate-arm run id.",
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
             label_source, calls, reused, identical }, paired { n, delta, z, p, mcnemar_p }, \
             transitions {}, flips { lost[], gained[] }, aa_floor, status, claim } }",
        ),
        mcp: Some(McpTool {
            name: "get_replay",
            description: "One traffic replay (M32) in full: the window it drew from and why the rest of the traffic was ineligible, the pinned cohort (`manifest_sha256`), both arms, who scored it and how far that judge is trusted, the paired delta (candidate − served) with z and p, gross transitions, and the flips — each request whose verdict changed, by event id, with both answers. `served.calls` is 0 by construction: the served arm is what production already answered. `policy`, `paired.mcnemar_p` and `aa_floor` are null when not measured, never 0. The delta is a fixed-set difference over the pinned cohort, not a claim about future traffic.",
            args: &["id", "project"],
            ..McpTool::DEFAULT
        }),
        cli: Some(&["replays", "show"]),
        render_kind: Some("get_replay"),
        doc: "One traffic replay: both arms and the `replay` report block.",
        ..Endpoint::DEFAULT
    },
];
