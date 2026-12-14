//! The operator journeys (track residue, M32): `why-red`, `replay-my-change`, `propose-cases`.
//!
//! Unlike the reporting prompts next door these are about *acting* on an eval, so each one is
//! explicit about where its authority ends:
//!
//! * `why-red` only reads. It ends by naming a targeted re-run and does not start it.
//! * `replay-my-change` is the one prompt that asks for a write — `start_replay`, which spends
//!   money — and says what to do when that tool is not listed (the server is not in operate mode).
//! * `propose-cases` reads, and hands the rest to a human: an agent cannot change ground truth
//!   through this server, and the prompt says so rather than leaving it to be discovered as a 403.
//!
//! A prompt is only text: whether a write happens is still decided by the tool list
//! (`LIGHTTRACK_MCP_ALLOW_WRITES`) and by the API key. `prompts_catalog_tests` holds every tool
//! name a prompt mentions to the contract's catalog, and every write tool to the operate surface.

use serde_json::Value;

use crate::prompts::{arg, def};

/// The `prompts/list` entries for the journeys in this module.
pub(crate) fn defs() -> Vec<Value> {
    vec![
        def(
            "why-red",
            "Explain a red benchmark gate from recorded evidence and name the targeted re-run to request. Read-only.",
            &[
                arg("benchmark", "benchmark id", true),
                arg("run", "run id to explain (default: the run the gate read)", false),
            ],
        ),
        def(
            "replay-my-change",
            "Replay recorded traffic against a candidate model or prompt and read the result. Starts a paid job: needs operate mode.",
            &[
                arg("project", "project id", true),
                arg("name", "use case name (`all` for the unfiltered window)", true),
                arg("candidate", "candidate spec, e.g. claude/sonnet@low", true),
                arg("since", "window start, e.g. 7d", true),
                arg("system_prompt", "candidate system prompt text (optional)", false),
            ],
        ),
        def(
            "propose-cases",
            "Find the cases a benchmark should retire or add, and hand the proposal to a human. Read-only.",
            &[arg("benchmark", "benchmark id", true)],
        ),
    ]
}

/// Resolve one of this module's prompts; `None` when `name` is not one of them.
pub(crate) fn get<'a>(
    name: &str,
    a: &dyn Fn(&str) -> Option<&'a str>,
) -> Option<(&'static str, String)> {
    Some(match name {
        "why-red" => why_red(a("benchmark"), a("run")),
        "replay-my-change" => replay_my_change(
            a("project"),
            a("name"),
            a("candidate"),
            a("since"),
            a("system_prompt"),
        ),
        "propose-cases" => propose_cases(a("benchmark")),
        _ => return None,
    })
}

/// A value the user gave, or a placeholder plus the instruction to obtain it first.
fn or_ask<'a>(v: Option<&'a str>, placeholder: &'a str) -> &'a str {
    v.unwrap_or(placeholder)
}

fn why_red(benchmark: Option<&str>, run: Option<&str>) -> (&'static str, String) {
    let Some(b) = benchmark else {
        return (
            "Why is this benchmark red?",
            "Call `list_benchmarks`, show the result, and ask which benchmark to explain. Then \
             run the `why-red` prompt again with its id. Do not start any run."
                .to_string(),
        );
    };
    let which = match run {
        Some(r) => format!("run `{r}`"),
        None => "the run the gate named in `run_id`".to_string(),
    };
    let text = format!(
        "Explain why benchmark `{b}` is red, from recorded evidence only. This is a read-only \
         investigation: do not start a run.\n\n\
         1. Call `check_benchmark_gate` (benchmark `{b}`) and report `status` exactly as returned. \
         Only `regressed` is red. `partial`, `no_baseline` and `no_runs` are *unverified*, which is \
         a different finding — say which one it is. A `caveat` or a `judge_trust` block is part of \
         the answer, not a footnote: a regression measured by a judge that is not trusted is not \
         yet a regression. If the status is `pass`, say so and stop.\n\
         2. Call `get_benchmark_runs` (benchmark `{b}`) and take {which} as the red run. Give its \
         target, mean, case count and status. A run whose report carries `cases_run` is a targeted \
         re-run: it is never a verdict and never the run to explain — the gate skips it.\n\
         3. Call `get_benchmark_regression` (benchmark `{b}`, run = the red run). It diffs the run \
         against the previous whole run. List the flipped cases, pass-to-fail first, each with its \
         case index and the judge's reasoning, then the dimensions that moved. If the call is \
         refused because the instrument moved (the rubric or judge changed between the two runs), \
         that refusal is the finding: the two numbers are not comparable.\n\
         4. Call `get_benchmark_case_stats` (benchmark `{b}`) and give each flipped case's class. A \
         case marked `judge_check` is evidence about the judge, not about the change — say that \
         before blaming the change. A case that passed and failed across earlier runs of the same \
         target is noise until shown otherwise.\n\
         5. If the runs carry a `replay` block, this is a traffic replay: find it with \
         `list_replays`, call `get_replay` for it, and read `transitions`, `flips` and `aa_floor` \
         instead of step 3. Flips at or below the A/A floor are within what \
         the served configuration does to itself.\n\
         6. End with the cheapest next look, naming the flipped case indexes (at most ten). If \
         `enqueue_benchmark` is in your tool list, propose — and run only if the user says so — \
         `enqueue_benchmark` with benchmark `{b}`, `cases` set to those indexes, and a `max_cost_usd` \
         you state. Otherwise give the operator this line: \
         `lt-runner bench --benchmark {b} --cases <i,j,…> --gate`.\n\n\
         Say plainly what that re-run is. It is recorded `partial` with `partial_reason` \
         \"cases\", exits 4 under `--gate`, and is never a verdict or a baseline. It can show \
         whether the flips reproduce; it cannot turn the gate green. Only a whole run can."
    );
    (
        "Why a benchmark gate is red, and the targeted re-run to request",
        text,
    )
}

fn replay_my_change(
    project: Option<&str>,
    name: Option<&str>,
    candidate: Option<&str>,
    since: Option<&str>,
    system_prompt: Option<&str>,
) -> (&'static str, String) {
    let missing: Vec<&str> = [
        ("project", project),
        ("name", name),
        ("candidate", candidate),
        ("since", since),
    ]
    .iter()
    .filter(|(_, v)| v.is_none())
    .map(|(k, _)| *k)
    .collect();
    let (p, n, c, s) = (
        or_ask(project, "<project>"),
        or_ask(name, "<use case>"),
        or_ask(candidate, "<provider/model>"),
        or_ask(since, "<window, e.g. 7d>"),
    );
    let ask = if missing.is_empty() {
        String::new()
    } else {
        format!(
            "First ask the user for: {}. (`list_projects` and `list_use_cases` show what exists.) \
             Start nothing until every one is given.\n\n",
            missing.join(", ")
        )
    };
    let sp = match system_prompt {
        Some(_) => ", and `system_prompt` set to the candidate prompt text the user supplied",
        None => "",
    };
    let text = format!(
        "{ask}Replay recorded traffic of use case `{n}` in project `{p}` (since {s}) against the \
         candidate `{c}`, then report what changed.\n\n\
         **This starts a job that spends money.** It needs `start_replay`, which the server lists \
         only in operate mode. If `start_replay` is not in your tool list, this session is \
         read-only: do not look for another route. Give the operator this line and stop — \
         `lt-runner replay --project {p} --name {n} --candidate {c} --since {s} --gate` — or ask \
         them to restart the server with LIGHTTRACK_MCP_ALLOW_WRITES=operate and an operate key.\n\n\
         1. Agree a spend ceiling with the user before anything else. Then call `start_replay` \
         with `project_id` `{p}`, `name` `{n}`, `candidate` `{c}`, `since` `{s}`, `max_cost_usd` \
         set to that ceiling{sp}. `n` bounds the number of requests replayed (default 100, at most \
         1000). The candidate must be a model spec, not a URL.\n\
         2. The answer names `replay_id`. Poll `get_replay` (replay = that id) — not the job \
         queue, which this key cannot read. While `pending` is true, `status` is the job's \
         standing (queued, running, failed), not a verdict; wait and poll again, a few times at \
         most, then report that it is still running rather than guessing.\n\
         3. Once the report is recorded, read it in this order: `scored_by` (an outcome reference \
         involves no judge; a judge reading is only as good as its `judge` trust); `status`; the \
         `paired` delta (candidate minus served) with its p-value; `transitions` (how many \
         requests stayed passing, stayed failing, were lost, were gained, or had no verdict); and \
         `flips` — show a few lost requests by event id with both answers.\n\
         4. Read `aa_floor` before calling anything a regression or a win. It is how often the \
         served configuration disagreed with itself; null means it was never measured, not that \
         it is zero. Flips at or below the floor are not evidence. If it is null, say that an A/A \
         replay (`aa` true, no candidate) would measure it.\n\n\
         State the limit of the claim: a replay is a fixed-set difference over the pinned cohort \
         of recorded requests (`manifest_sha256`). It says what this candidate did on those \
         requests. It is not a claim about future traffic, and a stopped or cost-halted replay is \
         unverified, not a pass."
    );
    (
        "Replay recorded traffic against a change and read the result",
        text,
    )
}

fn propose_cases(benchmark: Option<&str>) -> (&'static str, String) {
    let Some(b) = benchmark else {
        return (
            "Which cases should this benchmark retire or add?",
            "Call `list_benchmarks`, show the result, and ask which benchmark to review. Then run \
             the `propose-cases` prompt again with its id."
                .to_string(),
        );
    };
    let text = format!(
        "Review which cases benchmark `{b}` should retire or add. You will read the evidence; a \
         human decides and applies.\n\n\
         1. Call `get_benchmark_case_stats` (benchmark `{b}`) and present the table. Name the \
         `saturated` cases (every target passed in every folded run: they measure nothing), the \
         `hard` ones (no target passed), and every case marked `judge_check` — those are kept \
         whatever their class, because they are evidence about the judge. Report `excluded`: runs \
         left out, and why.\n\
         2. Say how thin the evidence is. With fewer than about five folded runs per target, \
         \"saturated\" means \"has not failed yet\". And a case is only as discriminating as \
         the targets it was run against: with a single target that passes everything, every \
         case reads `saturated` — freshly mined ones included — so a mined case needs a target \
         that can fail it before retiring it means anything.\n\
         3. The proposal itself is made by the runner, not by you. Ask the operator to run, or run \
         it yourself if you have a shell in their checkout:\n\
         `lt-runner spec propose --benchmark {b} --runs 5 --from stats,outcomes,replays,regression \
         --out evals/<name>.proposal.json --md proposal.md`\n\
         It writes a file: cases to retire, and cases mined from outcomes, replays and regressions \
         to add, each with the proof it rests on.\n\
         4. Then stop and hand over. **You cannot apply ground truth through this server.** The \
         proposal is a file a human reviews in git; `lt-runner spec apply <proposal.json> --spec \
         <file>` edits the spec, and the change lands by a reviewed commit. An operate key is \
         refused on every ground-truth route — datasets, labels, rubrics, baselines, outcome \
         policies — by design, so the agent that is measured by a benchmark cannot rewrite it. Do \
         not try to work around that with a dataset, label or rubric write tool."
    );
    (
        "Cases to retire or add, handed to a human as a proposal",
        text,
    )
}
