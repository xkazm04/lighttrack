# Changelog

What changed, release to release, for the people who have to keep something in sync with it.

That last clause is why this file exists rather than "because projects have changelogs". One HTTP API
here is consumed by **three** client SDKs (`clients/python`, `clients/typescript`, `clients/rust`) and
by self-hosted deployments nobody in this repository can see. `clients/contract/openapi.baseline.json`
already records the published *shape* mechanically, and `crates/api/src/openapi.rs` fails the build
if a name leaves that shape without first being marked deprecated — but a machine-readable diff of
400 kB of JSON answers "what moved", never "should I care". This file is the second half: the
human-readable reason, in release order.

Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions are the `v*` tags that
[`release.yml`](.github/workflows/release.yml) and [`docker.yml`](.github/workflows/docker.yml) build
from. Grouped under `Added` / `Changed` / `Deprecated` / `Removed` / `Fixed` / `Security`.

**Where the entries before this file are.** This changelog starts here rather than being
back-filled: reconstructing per-release notes after the fact from a commit log produces something
that looks authoritative and is not, which is worse than an honest gap. For anything earlier, the
sources that were actually written at the time are `git log`, the dated entries in
[`docs/DECISIONS.md`](docs/DECISIONS.md), and the design notes in [`docs/design/`](docs/design/).

**Writing an entry.** One line per change a *user of the API, an SDK, or a deployment* would notice —
not one line per commit. An internal refactor with no observable effect belongs in the commit
message, not here. If a change touches the HTTP surface, say which route and which field, because
that is the line an SDK maintainer will grep for. The pull-request template asks about this so the
entry is written while the change is still fresh, not reconstructed at tag time.

## [Unreleased]

### Added

- **Comparison page** [docs/compare](docs/compare/README.md): LightTrack beside Langfuse, Promptfoo,
  Phoenix, Opik, DeepEval, Helicone and Portkey, a capability matrix plus ownership and footprint,
  every cell footnoted (a repo path for LightTrack, a source URL and check date for the others), and
  where each tool is stronger. Generated from `docs/compare/matrix.json` by
  `scripts/compare/render.py`; `crates/core/tests/compare_guard.rs` fails the build if a cited repo
  path disappears, an outside claim loses its date, or a cell says a bare "No".

### Track residue (M32): outcomes, replay, case mining, the operate key, harness bench

One section per track so three parallel branches merge without interleaving. Decisions are
`D-residue-*` in `docs/DECISIONS.md`; the brief is `docs/design/M32-residue.md`.

**Added**

- **Key scope `operate`** (track residue, D-residue-1): the key an agent holds. `POST
  /v1/projects/:id/keys {"scopes": ["read","operate"]}` (or `lt keys create --scope read --scope
  operate`). `operate` combines only with `read`; any other combination is a 400.
- **Error code `ground_truth`** (HTTP 403): a key carrying `operate` called a route that writes
  ground truth. The routes are listed in `docs/API.md` ("Ground-truth routes") and marked
  `x-ground-truth: true` in `/openapi.json`. SDKs that `match` on error codes gain one string.
- `POST /v1/benchmarks/:id/enqueue` accepts `max_cost_usd`; the worker runs the job under
  `min(--max-cost, max_cost_usd)`. MCP tool `enqueue_benchmark` gains the argument.
- `lt-mcp`: `LIGHTTRACK_MCP_ALLOW_WRITES=operate` lists and runs only the tools an operate key may
  call. `1|true|yes|on` behave as before.
- **Outcome ledger** (track residue, D-residue-3, `docs/OUTCOMES.md`): `POST /v1/outcomes` records
  what happened to an answer after it was served — `{ subject: "event:<id>" | "trace:<id>", signal,
  value?, actor?, observed_at?, id? }` — with an **ingest** key; `GET /v1/outcomes` lists them
  (`subject`, `signal`, `since`, `until`, `limit`, `cursor`). A client `id` makes the write
  replay-safe (identical 200, changed 409). A key carrying `operate` is refused 403 `ground_truth`.
  Subject kind `tool_call:` is reserved and answers 400.
- `lt outcomes add` and `lt outcomes list`; MCP read tool `list_outcomes`.
- SDKs: `outcome()` in the Python, TypeScript and Rust clients (fire-and-forget, returns the
  outcome's id), pinned by the shared fixture `clients/contract/fixtures/outcomes.json`.
- Store surface `outcomes` (table `outcomes`): SQLite and Postgres serve it; Firestore refuses it
  and both routes answer 501 there. Existing databases gain the table on start; no data changes.
- **Outcome policies and derived labels** (`docs/OUTCOMES.md`): `PUT
  /v1/projects/:id/outcome-policies/:name` stores a versioned rule (`lighttrack-outcome-policy/1`:
  signals mapped to `pass | fail | ignore | reference`, `settle_secs`, reference comparators
  `normalized_equal | member_of` over JSON pointers) with a **manage** key; `GET
  /v1/projects/:id/outcome-policies` lists every version. `POST
  /v1/projects/:id/outcome-policies/:name/derive` writes one label per settled answer, labeler
  `outcome:<name>@v<n>`, under a deterministic id, so deriving again is a replay.
- `GET /v1/outcomes/coverage`: answers, outcomes per signal, settled / pending / unresolved,
  derived pass and fail, the judge's agreement with the derived labels, and the hand-label count.
- `POST /v1/calibrations/compute` accepts `label_source`: `human` (default) or
  `outcome:<policy>[@v<n>]`. Calibration records gain `label_source` (absent = human).
- `GET /v1/judges/trust` accepts `source=human|outcome`, and its response (also `judge_trust` on
  `GET /v1/benchmarks/:id/gate`) gains `label_source` and `outcome_trust: { trust, reasons,
  calibration, label_source }`.
- `lighttrack-api`: `LIGHTTRACK_OUTCOME_TRUST=report|gate`, default `report` (D-residue-4). Under
  `gate`, an outcome-sourced verdict stands in for `trust` only when no human-sourced calibration
  exists.
- `lt outcomes status`, `lt outcomes derive`, `lt outcomes policy set|list`; `lt judges calibrate
  --label-source`; `lt judges trust --source`. MCP read tools `get_outcome_coverage` and
  `list_outcome_policies`.
- Store: table `outcome_policies` and column `calibrations.label_source`, added on start on SQLite
  and Postgres. Existing rows read as human-sourced; no stored result changes.
- **Case statistics** (`docs/BENCHMARK_FRAMEWORK.md`, "Which cases still tell the targets apart"):
  `GET /v1/benchmarks/:id/case-stats?runs=N` (read key) classes every case over the newest N
  comparable runs per target as `separating`, `hard` or `saturated` (`null` when a target never
  judged it), with pass counts per target, and sets `judge_check` where a human or outcome label
  contradicts the judge's verdict. Query: `runs` (default 5, 1-50), `label_source`, `threshold`.
  Runs left out are counted by reason in `excluded`. No store change.
- `lt benchmarks case-stats <id> [--runs N] [--label-source ...]`; MCP read tool
  `get_benchmark_case_stats`.
- `lt-runner spec propose --benchmark <id> [--runs 5] [--out evals/<name>.proposal.json] [--md
  <file>]` writes a `lighttrack-spec-proposal/1` file: `retire` lists saturated cases, `keep` lists
  saturated cases a label holds against the judge. The command edits nothing.
- **Traffic replay, judge-scored** (`docs/REPLAY.md`, D-residue-5): `lt-runner replay --project <p>
  --since 7d --candidate <provider/model[@effort]> --rubric <id> [--until] [--name] [--served]
  [--system-prompt-file] [--n 100] [--strategy recent|random|stratified] [--score-by auto|judge]
  [--report] [--report-md] [--no-store-answers]` re-asks recorded requests of a candidate and
  scores the served and candidate answers with the same rubric judge. The served arm makes no
  generation call; the candidate is called directly through the engine. No event is written and a
  candidate verdict carries no `event_id`. Needs the admin key. Zero eligible events is exit 1 with
  the reason named.
- `POST /v1/replays` (**operate** key; not a ground-truth route) registers a replay and returns the
  two run ids; `mode` accepts only `caller`. `GET /v1/replays` and `GET /v1/replays/{id}` (read key)
  list replays and return one with its `replay` report block. No store change: a replay is two
  benchmark runs under a benchmark whose `target` carries `replay`.
- `lt replays list|show`; MCP read tools `list_replays` and `get_replay`.
- Target kind `{"type":"served"}`: the served arm of a replay, on a run report's `target_kind`.
- **Outcome-scored replay** (`docs/REPLAY.md`): `lt-runner replay --score-by auto|outcome|judge
  [--policy <name>]`. `auto` scores by **outcome reference** when a policy with a reference signal
  covers every sampled request — both arms compared with the same reference, no judge call,
  `scored_by: "outcome_reference"`, `policy: "<name>@v<n>"` — and by the judge otherwise. An outcome
  scores only the answer it was about: a candidate is scored by the reference comparator, or takes
  the served verdict when byte-identical. With both scorers available the other reading is reported
  under `replay.also` and never decides the status.
- `replay.paired.mcnemar_p`: the exact two-sided McNemar p on the pass/fail flips, on every replay.
  `replay.paired.source` is `outcome` on an outcome-scored one.
- **`lt-runner replay --aa`** replays the served configuration against itself and records the
  self-disagreement rate; later replays of the same name, served target and scorer report it as
  `replay.aa_floor { run_id, disagreement, n }`. Without one the field is `null` ("not measured").
- **`lt-runner replay --gate`**: exit 0 `passed`, 3 `regressed`, 4 unverified, by the `bench --gate`
  contract (`docs/CI_GATE.md`). An outcome-scored verdict gates as stated; a judge-scored
  `regressed` needs a trusted judge to exit 3.
- The global `--max-cost` now bounds a replay's candidate arm; a replay it stops is recorded
  `partial`.
- **Queued replays** (D-residue-6): `POST /v1/replays` accepts `mode: "queue"` with `since`,
  `until`, `served`, `n`, `strategy`, `score_by`, `policy`, `system_prompt`, `aa`, `store_answers`
  and `max_cost_usd`, enqueues a **`replay_run`** job for `lt-runner serve` and returns it beside
  the registration. A project key must send `max_cost_usd`, may ask for at most 1000 requests and
  may not name an `http(s)` candidate. `GET /v1/replays/{id}` answers `{ pending: true, job, … }`
  until the run is recorded.
- Job kind `replay_run` (`POST /v1/jobs`, schedules, `lt-runner serve`).
- MCP write tool **`start_replay`** (listed under `LIGHTTRACK_MCP_ALLOW_WRITES=operate`).
- `GET /v1/replays` rows gain `aa` and `aa_floor`.
- **Mined case proposals** (`docs/BENCHMARK_FRAMEWORK.md`, "Mined cases"; D-residue-7): `lt-runner
  spec propose --benchmark <id> | --spec <file> [--from stats,outcomes,replays,regression]
  [--threshold]` now fills `add`: one entry per distinct input for served answers the judge passed
  and an outcome label failed (`judge_vs_outcome`, with a `proof` that the served answer fails the
  case and the reference passes it), events a replay lost (`replay_lost`) and events in the
  benchmark's regression dataset (`regression`; both `proof: null`). Entries hold event ids and
  sha256 hashes, never input or answer text. The file gains an `evidence` block: rows and distinct
  inputs, per signal, and what was withheld or skipped.
- `lt-runner spec apply <proposal.json> --spec <file> [--inline]` appends a proposal's `add` cases
  to a spec's case list and removes its `retire` cases, in the spec or its `cases_file`. It never
  removes a case carrying `holdout` and writes nothing to the server. `--inline` writes the scrubbed
  input text instead of leaving the case event-sourced.
- `lt-runner spec explain <case> --benchmark <id> [--proposal <file>]` prints one case's class,
  per-target record, mining signal and proof.
- Spec case keys `id`, `source { event, sha256 }`, `tier`, `mined { signal, at }`, `ref`, `env`.
  `BenchmarkCase` (the `dataset` of `POST /v1/projects/:id/benchmarks` and of a stored benchmark)
  gains the optional fields `id`, `source_event_id`, `tier`, `ref`, `env`, absent when unset. A
  case with only `input` and `expected` serialises and digests as before.
- **Event-sourced cases**: a spec case with `source.event` and no `input` is fetched from the
  server when `bench --spec` runs and checked against `source.sha256`. A case that cannot be
  fetched does not run: the run report carries `unresolved` and `partial: true`, the run's status
  is `partial`, the gate report (`lighttrack-gate-report/1`) carries `unresolved`, and `--gate`
  exits 4.
- Run reports name a case by `cases[].id` when the case has one, and
  `GET /v1/benchmarks/:id/case-stats` fills `cases[].id` from the benchmark's own case list.
- **Targeted re-run** (`docs/CI_GATE.md`, "Targeted re-runs"): `lt-runner bench --cases 3,7`
  (1-based indexes or case ids) runs only those cases, in every bench mode. `POST
  /v1/benchmarks/:id/enqueue` accepts `cases: [int]` and the MCP tool `enqueue_benchmark` gains the
  argument; an empty list, a zero, a non-integer, or an index past an inline case list is a 400,
  and `cases` with `pairwise` is refused. The run is recorded `partial`: its report carries
  `cases_run`, `partial: true` and `partial_reason: "cases"` (compare mode also
  `unselected_cases`), `--gate` exits 4, and `--write-baseline`, `--batch` and `--pairwise` are
  refused beside `--cases`. The gate report (`lighttrack-gate-report/1`) gains `cases_run` and
  `partial_reason` on such a run. `cases_planned` and the case indexes in the report stay those of
  the whole case list.
- A targeted re-run is never read as a whole run: the runner's paired baseline, the baseline-file
  seed, `GET /v1/benchmarks/:id/gate`, the default `against` of `GET
  /v1/benchmarks/:id/regression` and the dashboard's previous-run pick all skip it. `against=<id>`
  may still name one. `get_benchmark_runs` and `lt benchmarks runs` mark its row and leave its mean
  out of the trend line.
- MCP prompts `why-red` (args `benchmark`, `run`), `replay-my-change` (`project`, `name`,
  `candidate`, `since`, `system_prompt`) and `propose-cases` (`benchmark`). `why-red` and
  `propose-cases` name read tools only, apart from the `enqueue_benchmark` call `why-red` proposes
  and does not make. `replay-my-change` asks the agent to call `start_replay`.
- **Agent targets** (`docs/HARNESS_BENCH.md`, D-residue-8): a spec target `agent: { harness:
  claude-code, config: [CLAUDE.md, .claude/skills], config_ref?: <ref> }` beside `model` (and
  optional `label`, `effort`) runs a coding harness on each case as a task. For every (task,
  target) `lt-runner bench` cuts a detached git worktree at the case's `ref` (default `HEAD`) in
  the temp directory, replaces the listed config paths with the target's (from the working tree,
  or from `config_ref`), runs the harness there on the case's `input`, takes the change — new files
  included, the config overlay excluded — as a binary-safe patch, and removes the worktree on every
  exit path. The patch is the cell's candidate: scored by the rubric (an `exec` dimension applies
  it in the sandbox), stored on the score as `detail.candidate` (8192-character cap; the check
  receives the whole patch), and reported with `target_kind: "agent"`. `--gen-samples` runs each
  task again in a fresh worktree.
- The harness runs in edit mode with `--permission-mode acceptEdits` and `--disallowedTools Bash
  PowerShell`: edits inside the workspace are accepted, nothing is pre-approved, the host shells
  are denied, and `bypassPermissions` is never used. Only `claude-code` is accepted as a harness.
- An agent run is refused, before any harness run, when the rubric has an `exec` dimension and no
  `--sandbox` was passed, under `--pairwise`, under `--bare`, from the job queue, outside a git
  checkout, or when a `ref`, `config_ref` or config path does not exist.
- `lt-runner --agent-repo <dir>` (`LIGHTTRACK_AGENT_REPO`): the checkout agent workspaces are cut
  from; default, the one the runner is started in. `LIGHTTRACK_AGENT_TIMEOUT_SECS` (default 1800)
  bounds one harness run.
- Target kind `{"type":"agent","harness","config","config_ref"?}` on `BenchTarget`, accepted in the
  `targets` of `POST /v1/projects/:id/benchmarks` when a runner could run it (400 otherwise).
- Spec case key `env` is now read: its pairs are added to that case's `exec` checks
  (`check.env`), the case winning a clash. Spec target key `agent`.
- `examples/harness-bench/`: a spec, a one-dimension `exec` rubric and a three-task fixture with
  its check image.
- **Agent target identity** (`docs/HARNESS_BENCH.md`, "Identity"; D-residue-9): an agent target's
  run is keyed by `agent:<harness>@<digest>/<model>[@effort]`, where the digest is the first 12 hex
  characters of a sha256 over the config files' sorted paths and line-ending-normalised bytes, read
  from the working tree or from the commit `config_ref` names. That key is the run report's
  `target`, the score label and the matrix row. The run report gains an `agent` block: `identity`
  (`agent:<harness>@<digest>`), `config_digest`, `harness`, `config`, `config_ref`,
  `config_commit`, `label`, and `twin_of` on the second of two identical targets.
- Two agent targets reading byte-identical config are an A/A: both run, the later one's key takes
  `#2`, and the run says so before it starts.
- **`not_run`** on every compare-mode run report: the cells a spent seat or quota kept from running
  — each call that met the limit, and every cell of that target not started afterwards. The matrix
  summary's target rows carry `not_run` when it is above zero, the rendered comparison names those
  rows under the table, and the gate report (`lighttrack-gate-report/1`) carries `not_run` on a
  target that has any.

**Changed**

- `POST /v1/benchmarks/:id/enqueue` moves from **admin** to **`operate`** (D-residue-2). The admin
  key still works and needs no change. A project key carrying `operate` may now call it and **must**
  send `max_cost_usd`. A `manage` key is still refused.
- `POST /v1/labels` refuses a `labeler` that starts with `outcome:` (any case) with a 400: the
  prefix is reserved for labels an outcome policy derives. A script that posts such a labeler by
  hand must rename it.
- `lt-runner replay`: `--candidate` is no longer required when `--aa` is given; `--rubric` is no
  longer required when an outcome policy scores the replay. A replay with neither a covering
  policy nor `--rubric` now exits 1 before generating, naming what is missing. The default
  `--max-cost` ($25) applies to the candidate arm: pass `--max-cost 0` for the previous unbounded
  behaviour.
- `POST /v1/replays`: an unknown `mode` is still a 400, with a new message naming both modes; in
  queue mode `candidate` may be omitted with `aa: true`.
- `replay.paired.mcnemar_p` was always `null` and is now a number on new replays. A candidate-arm
  run report's `judge_model` is `null` when no judge scored the replay.
- `POST /v1/projects/:id/benchmarks` refuses a `target` object carrying the key `replay` (400): the
  key is reserved for replay benchmarks, which `POST /v1/replays` registers. A caller keeping its
  own note under that name must rename it. A `served` target in a comparison matrix is also a 400.
- `POST /v1/calibrations` ignores a client-sent `label_source`.
- `lt-runner spec propose`: `--from` now defaults to `stats,outcomes,replays,regression` (was
  `stats`), so a default run reads the project's labels, outcome policies and replays and fails if
  the store cannot serve them (Firestore has no outcome ledger: pass `--from stats`). `--benchmark`
  is no longer required when `--spec` is given. With no finished run the command no longer fails
  when a source other than `stats` was asked for.
- `POST /v1/projects/:id/benchmarks` refuses a `dataset` case whose `tier` is not `separating`,
  `hard` or `saturated` (422). The key did not exist before.
- **An agent target's run report `target` is its identity key, not its label** (it was the spec
  `label`, or `agent:<harness>/<model>`, for the one milestone agent targets existed). The label is
  still on the report as `prompt_label` and `agent.label`. A history recorded under a label is not
  found by the new key, so the first run after upgrading has no baseline (`--gate` exits 4), as
  does the first run after any edit to a config file. Agent targets were unreleased before this.
- **A cell stopped by an exhausted seat or quota is no longer an errored case**, for every target
  kind. Before: the call that met the limit counted in `errored_cases` (1) and the cells after it
  in `skipped_cases` and `latched_cases`. Now: `errored_cases` does not count it; `not_run` and
  `skipped_cases` count it and the cells after it; `latched_cases` is unchanged (the cells after
  it). The run's status was `partial` and still is, `--gate` still exits 4, no score was or is
  written for those cells, and `exhausted: {wait_secs, detail}` is unchanged. A reader that summed
  `errored_cases` to detect a seat stop should read `not_run`. A **refused** target is unchanged.
- An agent target's patch reaches its `exec` check byte for byte: `check.trim` (default `true`)
  is not applied to it. It was, which removed the patch's final newline and made `git apply`
  reject every patch (found by the first `--sandbox docker` run of the example; no released
  version had agent targets).
- The console line of an exhausted target now reads `NOT RUN: <n> of <cases>` (the count includes
  the call that met the limit; it was the count of cells after it).
- Applying a proposal changes the spec digest: the next `bench --spec --gate` has no baseline and
  exits 4 until a new baseline is written, as after any edit to a spec's cases.
- Firestore: `insert_calibration` refuses a record that carries `label_source` (501) instead of
  storing it without the field.
- MCP `prompts/list` returns ten prompts, not seven, and "prompts never trigger writes" no longer
  describes all of them: `replay-my-change` steers to the write tool `start_replay`, which is listed
  only under `LIGHTTRACK_MCP_ALLOW_WRITES=operate` (or the full switch). In a read-only session the
  prompt still resolves and tells the agent to hand the operator a command instead.
- Compare-mode run reports gain `unselected_cases` (0 on a whole run).
- A `dataset` case whose `env` carries a name that is not a variable name, or one that looks like a
  credential (`KEY`, `TOKEN`, `SECRET`, `PASSWORD`, `CREDENTIAL`, `COOKIE`), is now refused: by
  `bench --spec` when the spec is read and by `POST /v1/projects/:id/benchmarks` (400). `env` was
  stored and unused until now, so no run changes; a spec carrying such a name must rename it. A
  case `ref` that git would read as an option or a range is refused the same way.
- A case's `env` is now **used**: in compare mode (a benchmark with targets) it is added to that
  case's `exec` checks, for every target kind. A benchmark with targets, `exec` dimensions and
  cases that already carried `env` hands its checks those variables from this release on. A
  benchmark with no targets (stored outputs) does not apply it.
- `target_kind` on a compare-mode run report is the target's own kind word (`model`, `http`,
  `served`, `agent`); it was `model` for anything that was not `http`.

## [0.0.9] — 2026-12-14

The viewer release: a read-only web viewer served by `lighttrack-api` at `/ui/` (overview, runs,
run-to-run diff on the CI gate's paired test, Judge page), `lt ui`, and the answer each case was
judged on kept on its score.

### Added

- **Read-only web viewer** at `/ui/`, served by `lighttrack-api` itself (server-rendered with maud
  and vendored htmx; no Node toolchain): an overview (benchmark matrix and Judge Card), the runs
  list (`/ui/runs`), a run-to-run diff (`/ui/diff?a=&b=`) with the CI gate's paired per-case test,
  a Judge page (`/ui/judge`), and live refresh while a run is in progress. Every page reads through
  the `/v1` handlers with the browser's key, so it sees what `curl` with that key would; in enforced
  mode the key is typed into the page and kept in the tab's `sessionStorage`, never in a URL or a
  cookie. See [docs/VIEWER.md](docs/VIEWER.md).
- **`lt ui [--no-open]`**: checks the API's `/health`, prints `<base>/ui/` and opens it in the
  default browser (no shell involved; `http`/`https` only). An unreachable API prints how to start
  it and exits 1.
- **Answers stored on scores**: `lt-runner bench` stores each candidate's answer on its score as
  `detail.candidate = {"text": "...", "truncated": true}` (capped at 8192 characters; `truncated`
  omitted when false; the key is absent when no answer was stored). `--no-store-answers` turns it
  off.
- `lt demo`'s "Next:" block now starts with `View it: <base>/ui/`.

### Changed

- **D2 superseded by D29**: LightTrack now ships a read-only web UI instead of deferring every view to
  Looker Studio / Grafana ([DECISIONS](docs/DECISIONS.md)).
- The paired significance test behind the CI gate moved to `lighttrack-core::stats`
  (`paired_compare`), so the gate and the viewer's diff page compute the same verdict. Gate behaviour
  is unchanged.

## [0.0.8] — 2026-12-13

The first-run and CI release: `lt demo` / `lt init` / `lt doctor`, a zero-config loopback boot, the
public Lab, and the eval-gate GitHub Action. Everything recorded since this changelog started
(2026-09-05, after v0.0.7) is in this release.

### Added

- **GitHub Action eval gate** (`uses: xkazm04/lighttrack@<tag>`, root `action.yml`): gates a pull
  request on a benchmark spec committed in the repo, against a committed per-case baseline, on a
  throwaway loopback LightTrack or your own server; sticky PR comment per spec plus the job summary;
  `on-unverified: warn|fail`. See `docs/CI_GATE.md` and `examples/eval-gate/`.
- `lt-runner bench --spec <file.yml>` (YAML benchmark definitions; unknown keys are errors),
  `--baseline` / `--write-baseline` (`lighttrack-baseline/1`), `--report` (`lighttrack-gate-report/1`
  JSON) and `--report-md` (the PR comment), `--project`.
- Releases publish a signed `SHA256SUMS`.
- **`lt demo`** replays the bundled Lab #1 recording (kubernetes issue triage, 4 models x 36 issues)
  into a running LightTrack: fetches issue text from GitHub by id (cached locally; `GITHUB_TOKEN`
  honoured), seeds events, verdicts and the maintainers' labels, records one benchmark run per
  target, and prints the matrix and a Judge Card whose κ the server computes. No API key needed.
  See `docs/LAB.md`.
- **`lt init`** wires a project into the current directory: creates or reuses it, mints an ingest key
  under enforced auth, writes `.env.lighttrack` and `rubric.example.json`, never overwrites without
  `--force`.
- **`lt doctor`** checks API reachability and version, auth mode, key scope, project, unpriced models,
  `lt-runner` version skew and the judge credential; prints the fix for each warn/fail; exits 1 on any
  fail (`--json` for an array).
- `lt --version` and `lt-runner --version`. `lt` can reach an `https://` deployment directly.
- **Public evidence cases** under `cases/` (schemas `lighttrack-case/1`, `lighttrack-case-recording/1`)
  and the Lab scripts under `scripts/lab/`; **`docs/LAB.md`** publishes Lab #1, including the judge's
  κ = 0.572 against the kubernetes maintainers (untrusted, below the 0.6 bar).

### Fixed

- A regression on an all-deterministic rubric exited 4 (the default judge's trust was `unknown`)
  instead of 3; deterministic verdicts no longer consult judge trust.

- **The API could not start for a first run.** An unauthenticated instance refused to boot unless
  `LIGHTTRACK_ALLOW_UNAUTHENTICATED` held its sentence, so the README's container one-liner and both
  `deploy/compose` files never started. A **loopback** bind (`LIGHTTRACK_BIND=127.0.0.1:…`, the
  default) now boots in dev mode and serves only requests whose `Host` is `localhost` / `127.0.0.1` /
  `[::1]` (403 otherwise, closing DNS rebinding). Wildcard binds still refuse.
- `deploy/compose` now defaults to `LIGHTTRACK_AUTH_MODE=enforced` and requires
  `LIGHTTRACK_ADMIN_KEY`; the container docs run enforced.

- **Server-side calibration** `POST /v1/calibrations/compute` (`lt judges calibrate --from-labels`):
  pairs a judge's stored verdicts with stored labels on the same events (overall, or one rubric
  `dimension`), computes n, per-class counts, κ, Pearson, MAE, RMSE, bias and agreement itself, and
  records a `provenance: server_computed` calibration. See `docs/CALIBRATION.md`.
- `CalibrationRecord` gains `provenance` (`client_claimed` | `server_computed`), `dimension` and
  `evidence` (`human_pass`, `human_fail`, `judge_pass`, `judge_fail`, `threshold?`, `agreement?`,
  `bias?`); store columns `calibrations.provenance|dimension|evidence` on SQLite, Postgres and
  Firestore. `GET /v1/judges/trust` takes `dimension=` and answers `reasons[]`.
- `POST /v1/traces/{id}/score` keeps `rubric_id` and `detail` (per-dimension breakdown); the server
  still owns `detail.coverage` / `detail.evidence_redacted_spans`. `lt-runner score-traces` sends both.
- `GET /v1/scores` takes `dimension=` (verdicts whose breakdown carries that key) and `scored_by=`.
- **Replay-safe writes** (`docs/API.md`, "Replays"): an identical replay answers `200` with the stored
  record, a different body under the same key answers `409 conflict`. Applies to `POST /v1/scores`
  (keyed by `id`), `POST /v1/labels` (keyed by the new optional client `id`; `lt labels add --id`,
  MCP `record_label.id`) and `POST /v1/projects/{id}/rubrics` (keyed by `name` within the project,
  against its newest generation; the 409 names `POST /v1/rubrics/{id}/versions`).
- Rubric dimension **`allow_na`** (`llm` only, refused with a `floor`): the judge may answer *not
  applicable*; the dimension leaves the overall and the other weights renormalise.
  `ScoreDetail.dimensions[]` gains `not_applicable`. See `docs/BENCHMARK_FRAMEWORK.md` §3f.

- Rubric dimension kind **`grounding`** (`docs/BENCHMARK_FRAMEWORK.md` §3e): claims cut from the
  output, each verified against the case's evidence passages, scored supported over claims issued;
  zero claims leaves the dimension unscored. Engine entry point `run_rubric_judge_with_evidence`;
  any path without evidence refuses it by name. `ScoreDetail.dimensions[]` gains `voided` and
  `grounding` (per-claim verdicts, `missing_verdicts`, `stray_verdicts`, instrument `version`).
- **`lt-gateway`** (`crates/gateway`, `docs/GATEWAY.md`): an OpenAI-compatible
  `POST /v1/chat/completions` on loopback for local apps, routing a use case (from `gateway.toml`)
  or a literal `provider/model[@effort]` through the engine's provider dispatch — `claude -p` and
  `codex exec` on subscription seats, or the HTTP providers. Fails over to the next seat on a usage
  limit and holds the exhausted seat out for `cooldown_secs`; records every attempt as an event on
  one `trace_id` (failed primary = `error` + `provider_failed`, the answer = `fell_back`); refuses
  with 429 before any spend when `/v1/limits/status` says the project is enforcing. Responses carry
  `lighttrack.attempts`, `x-lighttrack-served-by` and `x-lighttrack-fell-back`. Message arrays
  reach OpenAI-shaped providers natively and the CLIs as one rendered prompt
  (`lighttrack.transcript`); `tools` pass through `openai`/`openrouter` verbatim (answer:
  `tool_calls`) and are refused up front, naming the target, on any route with a target that
  cannot run them; `stream: true` delivers the finished answer as SSE chunks.
- `lighttrack-engine`: `ChatRequest` / `ChatOutcome` / `generate_chat` — a conversation (+ tools) as
  the generation input. `generate` / `generate_deterministic` keep their signatures and are
  single-turn wrappers over it; every adapter's request body now reads a `ChatRequest`.
- `/gateway-onboard` skill: benchmark both seats on a difficulty-graded corpus for one use case and
  write the route (and its fallback, when measured fit) from the scorecard.

- **Judge eval corpus.** `crates/engine/evals/judge/corpus.json` records whole verdicts — overall,
  pass, per-dimension scores and floor hits, agreement, parse accounting — for known cases, replayed
  through the real prompt/scorer/aggregate path with the provider call canned. It runs inside
  `cargo test --workspace`, so a reworded judge prompt or a changed aggregation can no longer move
  what a score *means* with the suite green. Declared as the `judge-eval` capability in
  `.ai/manifest.yaml` and run by `scripts/gates.sh`.
- **`CODEOWNERS`** (`.github/CODEOWNERS`), so GitHub requests a review by itself instead of relying
  on someone — or some agent — remembering to.
- **This file.**
- **`crates/core/tests/blocking_gate_guard.rs`** — `.ai/manifest.yaml`'s `controls.ciHardPass` /
  `ciAdvisory` grades are now checked against `.github/workflows/ci.yml`'s `continue-on-error:`, so a
  gate the manifest calls blocking cannot quietly become advisory (and the reverse). Runs inside
  `cargo test --workspace`.
- **`AGENTS.md`** — a pointer to the canonical `CLAUDE.md` for the tool ecosystems that read that
  filename, plus `crates/core/tests/guidance_guard.rs`, which fails the build if a declared guidance
  projection carries a command or stops naming the canonical file.

### Security

- **`release.yml` and `docker.yml` no longer grant write workflow-wide.** Both are `contents: read`
  at the top now, with `contents: write` (attaching release assets, uploading signature bundles) and
  `packages: write` (pushing to GHCR) granted only to the jobs that use them — so the token sitting
  beside `cargo build`'s build scripts and proc macros can no longer publish or rewrite anything.

### Changed

- **Paired evidence gates on its own.** A compare benchmark with a comparable previous run now
  answers `passed` / `regressed` from the paired per-case test even without a `baseline_score`
  (before: `no_baseline`, exit 4). A set `baseline_score` still adds the floor; either firing is
  `regressed`.
- A gate run in which no target judged a single case exits **1** (errored), not 4.
- **`actions/` (the lt-agent relay prompt library) is now `relay-actions/`.** An unset `actions_dir`
  on a device that only has `actions/` keeps working with one deprecation warning; an explicit
  `actions_dir` is used as written.
- The API accepts `http://` loopback benchmark targets when it booted in the unauthenticated
  loopback mode (so a CI job can benchmark the service it just started); every other posture keeps
  refusing them.

- **Trust is earned** (`docs/CALIBRATION.md`): `trusted` now needs κ ≥ max(bar, 0.6) **and** n ≥ 30
  **and** ≥ 10 human labels in each class **and** known class counts. `low_n` is binding. A
  `POST /v1/calibrations` without `human_pass`/`judge_pass` is stored but can never be trusted, and
  stored rows are re-read under the evidence rule, so pre-existing small or count-less calibrations
  read `untrusted` with `reasons`. `lt-runner calibrate` applies the same rule (exit 5 on a small set).

- **`.githooks/pre-commit` now also checks formatting**, on the staged `.rs` files only, so a
  `cargo fmt --check` violation is caught at commit rather than after a push and a runner boot.
  `LIGHTTRACK_SKIP_FMT=1` bypasses it; a machine without `cargo` gets an announced skip. The compile
  and test gates stay at `pre-push`, deliberately — see `CONTRIBUTING.md`.
- **`.ai/manifest.yaml` declares `guidance.canonical`.** The root `CLAUDE.md` is the authoritative
  agent guidance; `.claude/CLAUDE.md` is a projection of it and is currently listed under
  `guidance.staleProjections` because it still carries generator scaffold that contradicts it.

### Fixed

- `POST /v1/scores` with an id that already exists answered `500 "UNIQUE constraint failed: scores.id"`;
  it now follows the replay rule (200 identical / 409 conflicting) on SQLite and Postgres, and Firestore
  no longer silently overwrites the stored verdict (create-only, like events).
- `GET /v1/labels` and `GET /v1/calibrations` returned a `next_cursor` on a page that was not full;
  the cursor now comes only with a full page.
- `LIGHTTRACK_DATABASE_URL=sqlite://path?mode=rwc` (the sqlx form) failed "unable to open database
  file" because the query string stayed in the path. `mode=rwc` is accepted (it is what the store
  does); any other mode or parameter is refused at boot rather than ignored.

- **A model-scoped usage cap now counts the traffic it would reject.** `LimitScope::matches` decides
  a `{"model": "gpt-4o"}` rule *applies* by canonical family (so it catches `gpt-4o-2024-08-06` and
  `openai/gpt-4o`), but `usage_since_scoped` computed the number that rule is *evaluated against*
  with raw string equality — in all three store backends — and `GET /v1/limits/usage?by=model`
  attached rules to rows the same way. On a provider that ships dated snapshots, such a cap reported
  `current ≈ 0` on `GET /v1/limits/status` forever: `warn_at` never fired, `breached` was never true,
  and the rule still read as configured and enforcing. Membership is now decided once
  (`lighttrack_store::scope_usage`, folding the grouped rollup through `LimitScope::matches`), so the
  gate, `/v1/limits/status`, `/v1/limits/usage` and the alert attribution report the same scope.
  **Operator note:** a deployment that has been living under a silently inert model cap starts being
  enforced on upgrade — `current`, `ratio` and `breached` on those rules will jump from ~0 to the
  real in-family spend. Exact-value dimensions (provider / name / api_key / customer) are unchanged
  and keep exact semantics; unscoped rules are unchanged. A backend that cannot serve the grouped
  rollup answers 501 `unsupported` rather than a short count.
- **A billing webhook duplicate that arrives while its first attempt is still persisting is refused with 409**, not acknowledged: a batch that then rolls back was reported done to the provider, which never resends. Only a committed delivery id short-circuits.

<!--
Template for the next release — copy, do not delete:

## [x.y.z] — YYYY-MM-DD

### Added
### Changed
### Deprecated
### Removed
### Fixed
### Security
-->
