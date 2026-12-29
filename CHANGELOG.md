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

## [0.0.15] — 2026-12-29

A small release on top of 0.0.14: a stopped judging run keeps what you paid for, and a screener that did not work is gone.

**Before you upgrade:** `rules` is no longer a screener. A command, job or stored schedule that names it stops with an
error, so change it first (see Removed). The HTTP routes, the database and the SDKs did not change.

### Added

- **Lab #4** ([docs/LAB.md](docs/LAB.md)): asked only how an agent's run ended, the judge agreed with a benchmark's own check
  at κ 0.74 and 0.84 on 228 new runs. The rubric is `cases/trace-screening/rubric-outcome.txt`.

### Removed

- **`score-traces --screen rules`**, and `"screen": "rules"` in a job or schedule. It ranked failures no better than
  chance on 1,368 labelled runs. Both now stop with an error that says what to use: `model:<judge spec>`, or
  `--sample-every` for a free random sample. Change a stored schedule that names it.

### Fixed

- **Stopping `score-traces` no longer loses verdicts already paid for.** Each is stored when it arrives and not after
  the last one. With `--jobs` above 1, the printed lines now come in the order the judge finished.

## [0.0.14] — 2026-12-28

Judge whole agent runs without paying to judge all of them. A small model reads every run and picks
which ones the judge sees; on 456 labelled runs that found 2.5 times the failures random sampling did
([Lab #3](docs/LAB.md)). Also: name how your runs fail and count it, and find benchmark cases that
are too easy or broken.

**Upgrade if you judge with the `claude` CLI.** Until now a Claude judge had your tools and MCP servers
loaded while it read text you may not trust (see Fixed).

**Before you upgrade:**

- Judging through `claude` needs Claude Code 2.1 or later. An older one stops with an error about
  `--tools`.
- The judge's context is smaller than before, so calibrate a Claude judge again before relying on its
  earlier trust.
- The Rust SDK's time fields changed type (see Changed). The Python and TypeScript SDKs did not change.
- Three tables are added on start, on SQLite and Postgres. Nothing existing is altered.

### Added

- **Whole-trace judging on a budget** ([docs/TRACE_JUDGING.md](docs/TRACE_JUDGING.md)). `lt-runner
  score-traces --evidence trace` judges every step of an agent's run, not only its first and last message.
  `--screen rules|model:<spec>` looks at every settled trace first and `--budget N` caps how many the
  judge reads: a random slice, then the most suspicious. `--plan` prints the cost and calls nothing.
  Without the new options the command does what it did. New routes: `POST`/`GET /v1/trace-screens`.
- **Lab #3** ([docs/LAB.md](docs/LAB.md)): on 456 labelled agent runs, a small model picking what the judge reads
  found 2.5 times the failures random sampling did; the free rules did no better than random.
- **Failure modes** ([docs/FAILURE_MODES.md](docs/FAILURE_MODES.md)). `lt-runner failures propose` reads traces
  and drafts a list of the ways they go wrong; `lt failures freeze` fixes it; `lt-runner failures tag` marks
  traces under it; `lt failures summary` counts them. New routes: `/v1/failure-taxonomies`,
  `/v1/trace-annotations`, `/v1/failure-modes/summary`. Six MCP tools; the two that create and freeze a list
  need full write mode. SQLite and Postgres; Firestore answers 501.
- **`lt-runner spec fairness`** runs each benchmark case several times on your model and on a stronger one,
  and says which cases are too easy, out of reach or suspect. It changes nothing in the suite.
- `POST /v1/traces/{id}/score` accepts `evidence: "root" | "trace"`. A `trace` verdict goes stale as
  `changed` when a step is added.

### Security

- **Dependencies updated past eleven RustSec advisories** (compatible updates, `Cargo.lock` only):
  `rustls` 0.23.49 and `rustls-webpki` 0.103.17 (TLS 1.3 handshake messages accepted across
  encryption levels, a ServerHello downgrade to classical key exchange, TLS secrets in `Debug`
  output, unbounded Brotli certificate decompression, distrusted intermediates accepted);
  `webpki-roots` and `webpki-root-certs` 1.0.12 (distrusted emSign intermediates); `serde_json`
  1.0.157 (stack overflow on untrusted input, `RawValue` skipping validation, a non-UTF-8 error
  message); `url` 2.5.9 (stack overflow in `Url::origin()`); `ctutils` 0.4.9 (non-constant-time
  comparisons). `serde` 1.0.230 and `pin-project-lite` 0.2.19 replace yanked releases. `chrono` was
  still reported as unmaintained (RUSTSEC-2026-0543), with no maintained release to move to; it is
  replaced in the next entry.
- **`chrono` is gone from the dependency tree** (RUSTSEC-2026-0543, unmaintained): `cargo deny check
  advisories` reports nothing. Timestamps are LightTrack's own type (`lighttrack_core::time`, D73),
  with `jiff` 1.1.1 for the clock.

### Changed

- **No timestamp changed shape when chrono left.** Stored rows, API bodies, exports and NDJSON keep
  chrono's bytes (`2026-05-31T00:07:14.110948400Z` in storage; `Z` with 0, 3, 6 or 9 fractional
  digits on the wire), every route accepts and rejects the timestamps it did with the same error
  text, and `/openapi.json` still describes them as `{"type": "string", "format": "date-time"}`. A
  build from source no longer compiles `chrono` or its time-zone crates.
- **Breaking, Rust SDK (`lighttrack-client`): its time fields are `lighttrack_client::Timestamp`,
  not `chrono::DateTime<Utc>`.** That is `OutcomeReport::observed_at`, and `LlmEvent::ts` /
  `received_at` on the event `EventBuilder::build` returns and `Client::track` takes. The
  `OutcomeReport::observed_at(..)` builder takes `impl Into<Timestamp>`, so a `jiff::Timestamp` passes
  as it is; from chrono, `Timestamp::from_timestamp(dt.timestamp(), dt.timestamp_subsec_nanos())`.
  What the SDK sends is unchanged, byte for byte.

### Fixed

- **A Claude judge no longer has tools.** Judge and generation calls through the `claude` CLI loaded the
  user's tools and MCP servers, which the model could call while reading an untrusted transcript. They now
  pass `--tools ""` and `--strict-mcp-config`, which also makes each call smaller by whatever those
  cost: 48k to 17k tokens on a machine with many MCP servers. This needs a `claude` CLI that knows `--tools`.
- **`lt-runner try` and `spec admit` price their judge calls** from the price book instead of reporting them
  as unpriced, so the dollars they print go up.
- MCP `score_trace` sends `rubric_id`. It advertised the argument and dropped it.
- **Benchmarking a coding agent from a git hook could write to the wrong repository.** Git's hook variables
  override the directory `git` is pointed at; the agent benchmark and `lt init` now drop them.

## [0.0.13] — 2026-12-15

Your judge might be copying the answer. Ours was: in Lab #2 it passed its trust bar at κ 0.80 while a
rule with no model scored 0.81 ([docs/LAB.md](docs/LAB.md)). Calibration now checks for that. The
MCP builder is also finished: tool-result evals, HTTP and OAuth templates, and a tools page in the
viewer.

**Before you upgrade:** a gate on a spec with a `mutants:` block can turn from passed to unverified
(exit 4, `spec_blind`) when its checks would miss a mistake; `lt-runner spec check` names the cases.
`lt demo` needs `--reset` on a project seeded by an earlier version.

### Added

- **Is the judge better than a rule?** Every calibration also scores the best of a few rules with no
  model on the same labelled pairs (one of the rubric's mechanical checks, or the case's expected value
  found in the answer). It says when the judge is no better than the rule, or is ahead by less than the
  labels can show. No extra judge calls. It never changes `trusted`, an exit code or a gate. Covers
  `lt judges calibrate --from-labels`, `lt-runner calibrate` and label sprints; needs 30 labelled pairs.
  Shown by `lt judges trust`, MCP `get_judge_trust`, the viewer's Judge Card, `lt demo` and `--report`.
  See `docs/CALIBRATION.md`, "Is the judge better than a rule?".
- `GET /v1/judges/trust` and `POST /v1/calibrations/compute` answer an optional `baseline` (`rule`,
  `kappa`, `judge_kappa`, `lo`, `hi`, `n`, `standing`, `message`); records store `evidence.baseline`.
  `POST /v1/calibrations` keeps a client's after a range check (an impossible one is a 400).
- **Rubric setting `hide_expected`** keeps the case's expected answer out of the judge's prompt, in
  single, batched and pairwise judging; mechanical checks still compare with it. Accepted on `POST
  /v1/projects/{id}/rubrics` and `POST /v1/rubrics/{id}/versions` (omitted inherits; a non-boolean is a
  400), in `lt rubrics create` and `version --file`, in a spec's `rubric:`, and by MCP `create_rubric`.
  Changing it makes a new version, so trust starts again; the same name with another value is a 409.
  New nullable column `rubrics.hide_expected` on SQLite and Postgres, added on start; Firestore takes
  the field. Existing rubrics send the prompt they sent before. Judging on free text, without a rubric,
  cannot hide it. See `docs/BENCHMARK_FRAMEWORK.md` §3i.
- **Lane 2, "results are right" (MCP builder M8)**: rendered servers gain an eval harness
  (`npm run eval`, `python -m <module>.eval`), a loopback HTTP target that runs a model with the
  server's own tools, executes read-only calls, records destructive ones as intents and never runs
  them (non-destructive writes only with `MCP_EVAL_SANDBOX=1`), ignores the case's reference, and
  answers with the transcript. An expected call may carry `result` constraints (JSON Pointer → one
  operator), scored by the new `tool_call` part `result`; an expectation may carry a reference
  `answer`, which a tool-use rubric's model-judged dimensions read instead of the raw documents.
  `lt mcp evals init --results` writes `results.yml` with an `answer_correct` dimension;
  `lt mcp evals check` refuses result constraints on destructive tools (`MF-EVAL-INTENT`);
  `lt-runner spec check` gains the `result_perturb` operator. D61-D63.
- **Streamable HTTP and an OAuth 2.1 resource server in both MCP templates (MCP builder M9)**:
  `npm run start:http` / `python -m <module>.http` serve the same tools over stateless Streamable
  HTTP (MCP 2026-07-28, with the SDKs' fallback for clients that still send `initialize`) on
  `127.0.0.1:8789/mcp`. With `MCP_AUTH_ISSUER` and `MCP_AUTH_JWKS_URL` set the server verifies JWT
  access tokens (asymmetric signature, issuer, audience = `MCP_RESOURCE_URL`, expiry, scopes),
  serves RFC 9728 Protected Resource Metadata and answers 401 / 403 with the `resource_metadata`
  challenge; the client's token never reaches the upstream API. Host and Origin are checked on every
  request. stdio stays the default entry. TypeScript adds `jose` and `@modelcontextprotocol/node`;
  Python pins PyJWT and uvicorn (both already required by `mcp`). A plan may declare
  `server.oauth: {scopes}`. D64-D66.
- **`/ui/tools` in the viewer (MCP builder M10)**: each MCP tool's production numbers (calls,
  errors, error rate, p95, last seen, from `tool_calls`) beside its tool-use eval (cases passed and
  pass rate from the benchmark's newest run that lists cases), one row per tool with a reading:
  *clean*, *passes eval, errors in production*, *fails eval, clean in production*, *fails both*,
  *not called in production* or *no eval case*. `window=24h|7d|30d|all` (default `7d`) narrows the
  production side. A Tools tab joins Overview · Runs · Judge. `lt mcp report --benchmark` prints the
  same join from `lighttrack_core::tool_report`, now with a Reading column. D67.
- **`lt-runner spec check --from-run <run id>` (MCP builder M10)**: also breaks the answers that run
  passed, read back from the API, at zero model calls. A second kill table is held to `must_kill` on
  its own, arguments the model sends that no case constrains are listed as `unchecked`, and a case
  with no synthesisable answer is cleared when a real one passes it. Reported as
  `mutation.from_run`. D68.
- **`lt-runner spec admit` and the case key `fixes` (MCP builder M10)**: a case added because a tool
  failed in production must fail with the catalog that had the failure (`--before`) and pass with the
  current one, every answer of `--samples` on both sides. Both are recorded in the attempt ledger
  (`lighttrack-admission/1`), and `spec check` exits 4 while a `fixes` case has no admission for the
  case as it reads now. D69.
- **The gate reads its own mutation check (MCP builder M10)**: a `passed` run whose spec has a
  `mutants:` block and whose checks are blind to a mistake now exits 4 (unverified) with the reason
  `spec_blind: …`. **This can turn a green gate yellow**: `lt-runner spec check` names the cases to
  tighten, and a spec with no `mutants:` block is unaffected. Regressions still exit 3.
- **Caller tools on the Anthropic Messages API (MCP builder M10)**: an `anthropic` target may carry
  `tools_file`, and `lt-gateway` serves `tools` and `tool_calls` on an `anthropic` target, when
  `ANTHROPIC_API_KEY` is set. Requests and answers keep the OpenAI shape. Without the key the run (or
  the gateway request) is refused before any call, naming it. D71.
- **A Claude Code plugin marketplace file (MCP builder M10)**: `.claude-plugin/marketplace.json` lists
  one plugin, the `lighttrack-mcp-builder` skill with `lt-mcp` as a read-only MCP server. Add a
  checkout with `/plugin marketplace add <path>`. The binaries are not bundled. D72.

### Changed

- `lt demo`'s judge rubrics now carry the benchmark's mechanical checks and `hide_expected`, so a
  project seeded by an earlier version needs `lt demo --reset`; the command says so.

### Fixed

- **`lt mcp report --benchmark` read the oldest run, not the newest.** It picked "the latest run" by
  a `created_at` field that benchmark runs do not have, so every run tied and the last of the
  API's newest-first list (the oldest) won. It now takes the newest run by `started_at` whose report
  lists cases, the same rule as `/ui/tools` (D67).
- **`MF-SEC-02` no longer mistakes upstream credentials for authentication.** The rule ("no
  mutating tool on a non-stdio transport without authentication") was silenced by the plan's
  `server.auth`, which lists the credentials the server spends toward its API, not anything that
  authenticates callers. It now reads `server.oauth`; a plan that was clean only because it listed
  upstream credentials now fails the lint. The rendered HTTP entry enforces the same rule at
  startup: it refuses to serve a tool that is not read-only without OAuth, and refuses any
  non-loopback bind without it (D65).

## [0.0.12] — 2026-12-15

The launch release. Lab #2 found that our own judge passed its trust bar while its prompt showed it
half of the answer ([docs/LAB.md](docs/LAB.md)), and `lt demo` now replays that run. Also new: outcome
labels and traffic replay, label sessions and judge forge, an MCP server builder, and an experimental
harness bench.

**Before you upgrade:**

- `POST /v1/calibrations/compute` answers 400 `threshold_not_rubric` when an overall verdict is
  calibrated at a `threshold` other than its rubric's own (breaking; D31).
- Run reports and summaries count **paid** dollars in `budget_spent_usd` and `spend_usd`; seat calls
  are in `budget_seat_usd` and `seat_usd` (D35). A dashboard that summed the old fields will read lower.
- A case stopped by a spent seat is reported as `not_run`, no longer as an errored case (D60).
- `POST /v1/benchmarks/{id}/enqueue` accepts the new `operate` key scope as well as admin, and a
  project key must send `max_cost_usd` (D52, D53).
- A `labeler` starting with `outcome:` is refused, and `lt demo` needs `--reset` on a server that
  replayed an earlier recording.
- Harness bench (`agent` targets) is experimental: it has not been run with the real `claude` CLI.

### Added

- `lt demo` replays recording schema `lighttrack-case-recording/2` (see `cases/README.md`): every
  judge in `judges[]` gets its own rubric (a judge rubric's `context_file` is inlined as
  `context`), its verdicts are seeded on the same events under that rubric, and the output shows one
  Judge Card per judge plus one line comparing the server-computed kappas and the recorded flip
  rates. Schema-1 packs replay exactly as before; the judge rubrics and `sig-map.md` are embedded in
  the binary. An entry with `judge_card: false` supplies the matrix's pass rates without being
  calibrated or carded.
- **`lt demo` replays Lab #2** (72 issues, 4 targets, two judges; `docs/LAB.md`): the bundled recording
  and rubric changed, so use `--reset` on a server that replayed an earlier one. When GitHub's
  60-per-hour limit stops the fetch it keeps every recorded verdict and links the issues it could not
  load, so the numbers match the published ones without a token. "Next" links each judge's viewer page.
  Lab #1's files moved to `cases/issue-triage/lab1/`.
- A verdict that names its case but no run (`case_index` without `run_id`) is grouped by that case in
  the κ interval; it used to count as independent, which made the interval too narrow.
- Lab tooling: `scripts/lab/judge_lab.py` scores a run's stored answers with every other judge
  through `lt-runner calibrate --rubric-id` and measures each judge's flips; `run_lab.py --api-bin`
  runs on released binaries; `export_recording.py` writes schema 2.
- `CODE_OF_CONDUCT.md` (Contributor Covenant 2.1) and a social preview card
  (`docs/assets/social-preview.png`, regenerated from the HTML beside it).
- **Gate Budget: every paired verdict says what it could have seen.** A compare run that pairs with a
  previous run now records `significance.power` on its run report (`detectable_drop`, `power`,
  `alpha_per_comparison`, `sd_paired`, `paired_cases`, `cases_for`), the gate report
  (`lighttrack-gate-report/1`) copies it to `targets[].power`, and the PR comment gains one sentence
  under the table ("Passed. This run could detect a drop of 10.6 pts or more; a smaller one would
  pass unnoticed. 161 cases would detect 5 pts."). Additive keys; the schema id and every exit code
  are unchanged. See [docs/CI_GATE.md](docs/CI_GATE.md).
- **Labels on benchmark cells calibrate the judge.** `POST /v1/calibrations/compute` (and
  `lt judges calibrate --from-labels`) now pairs a `score:<id>` label with the verdict of that id,
  so a compare cell, which has no event, can be labelled and measured. `skips.unanchored_verdicts`
  now counts verdicts with neither an event nor a label of their own.
- **An interval on κ.** Every server-computed calibration carries a 95% interval resampled by case
  (`CalibrationRecord.kappa_lo`, `kappa_hi`; also the new nullable `session_id`). `GET
  /v1/judges/trust`, `GET /v1/benchmarks/{id}/gate` and the compute response gain an optional
  `interval {lo, hi, decided, labels_to_decide?, method}`; `lt judges trust`, the Judge Card and the
  gate report (`judge.interval`, and the PR comment's judge line) print it. The trust verdict and
  every exit code are unchanged: the interval qualifies, it does not decide. Three nullable columns
  on `calibrations`, added by the schema batch; no migration step.
- **Label sessions.** `POST /v1/label-sessions` samples a fixed queue from a benchmark's latest
  comparison (half from the cells the judge failed, half from those it passed, spread across cases),
  `GET /v1/label-sessions/{id}/next` hands out one blind item at a time, and
  `POST /v1/label-sessions/{id}/finish` writes the session's calibration when the whole queue is
  answered, or an `untrusted` one as soon as the judge can no longer clear the bar. Also
  `GET /v1/label-sessions` and `GET /v1/label-sessions/{id}`. `POST /v1/labels` takes an optional
  `session_id` (409 for a subject outside that session's queue); `Label` gains `session_id`, and
  `GET /v1/labels` a `session_id` filter. New table `label_sessions`, new nullable column
  `labels.session_id` with index `idx_labels_session`; both arrive with the schema batch, no
  migration step. New store surface `label_sessions`: full on SQLite and Postgres, refused (501) on
  Firestore. See [docs/CALIBRATION.md](docs/CALIBRATION.md), "Label sprint".
- **`lt labels sprint`.** Label a benchmark's stored answers in the terminal: `lt labels sprint
  --benchmark <id> --labeler <who>` opens a label session and asks one blind item at a time (`p`
  pass, `f` fail, `n` note, `s` skip, `q` quit), `--resume <session_id>` continues a session that
  was quit, `--show-judge` opens one that is not blind and certifies nothing. It prints the weighted
  2×2 table, κ with its interval, the verdict the gate now reads and one next step. `lt labels
  sessions` lists a project's sessions.
- **Corrected pass rate.** `GET /v1/benchmarks/{id}/corrected?matrix=&baseline=` (read key; MCP
  read tool `get_benchmark_corrected`; `lt benchmarks corrected <benchmark_id> [--matrix]
  [--baseline <target>]`) restates each target's pass rate in a comparison as what a person would
  have scored it, from the human labels on its cells: `targets[] {target, run_id, n_cells,
  n_labels, judged_rate, corrected_rate?, lo?, hi?, status, more_labels_for?}` with `status`
  `ok | insufficient_labels | stratum_unlabelled`. `baseline` adds a paired test on the cases
  labelled for both targets (`source: label`; under 10 such cases the row reads
  `insufficient_pairs` and no test is run). Computed on read, nothing stored, and no gate or exit
  code reads it. The viewer's diff page shows it under each run card when the status is `ok`. See
  [docs/CALIBRATION.md](docs/CALIBRATION.md), "Corrected pass rate".
- **Judge forge.** `lt judges forge --rubric <id> --judge <model>` cuts a judge's labelled pairs
  into a train half and a sealed half by a rule on the case, and scores pass thresholds on the
  train half; `--split <id> --unseal --trial <id>` reads the sealed half once for one candidate
  beside the stock judge (`better | not_better`); `--split <id> --accept` (admin key) mints the
  rubric version a `better` threshold earned. Routes: `POST /v1/label-splits`,
  `GET /v1/label-splits/{id}`, `POST /v1/label-splits/{id}/unseal` (a second call is a 409 carrying
  the stored result), `POST /v1/label-splits/{id}/accept`, `POST|GET /v1/judge-trials`. No judge is
  called and no calibration is written; the new version starts `unknown`. New tables
  `label_splits` and `judge_trials`, arriving with the schema batch, no migration step. New store
  surface `judge_forge`: full on SQLite and Postgres, refused (501) on Firestore. See
  [docs/CALIBRATION.md](docs/CALIBRATION.md), "Judge forge".
- **Judge forge, another judge as the candidate.** `lt-runner judge-forge --split <id> --judge
  <provider/model[@effort]>` re-judges a label split's train-half answers with another judge and
  posts one verdict per item; the API scores them against labels the runner never sees and stores
  a `judge_model` trial beside the stock judge's κ on the same items. New route
  `GET /v1/label-splits/{id}/items` (read key; the train half only, no label and no stock
  verdict); `POST /v1/judge-trials` also takes `judge` + `verdicts` (+ `cost_usd`). A judge model
  is never read on the sealed half and certifies nothing. See
  [docs/CALIBRATION.md](docs/CALIBRATION.md), "Another judge as the candidate".
- **`lt-runner bench --plan`.** Prints, per target, the generation and judge calls a run would
  make, the estimated cost, and the smallest drop its verdict could detect (predicted from the
  `sd_paired` of the run the target would pair against, at the planned case count and the verdict's
  α), then stops. It calls no provider, writes no run, creates nothing (a spec is looked up, not
  upserted; `--baseline` is read, not seeded) and exits 0. See
  [docs/CI_GATE.md](docs/CI_GATE.md), "Plan before you spend".
- **The seat/paid split reaches every report.** v0.0.10 stopped charging a seat's list price to
  `--max-cost` (`seat_list_usd` on the matrix summary, written when a seat ran something). On top of
  that release's rule, one classifier (`lighttrack_engine::Routing`, with `seat_metered` as its
  boolean form) now also decides it for `bench --plan` (a `seat (list price)` column), the replay
  candidate arm, and an `agent` target (metered as its harness's provider). The pre-flight line
  counts the seat calls; run reports gain `budget_seat_usd` beside `budget_spent_usd` (paid only),
  and the matrix summary always writes `seat_usd` beside `spend_usd`; `seat_list_usd` is kept as
  released. The leaderboard notes the seat share. A run's `cost_usd` is unchanged. DECISIONS D35.
- **Fixed: a label session stopped as futile always leaves its `untrusted` record.** A stop that
  came before any cell of one judge side was answered recorded nothing (`not_recorded:
  unmeasurable`); it now records the most the session could still have reached, with no agreement
  rate.
- **Run reports name their instrument.** Every run report records `judge`, the judge's canonical
  `provider/model` key, beside the existing `judge_model` and `rubric_id`.
- **MCP builder (mcp-forge track)** [docs/MCP_BUILDER.md](docs/MCP_BUILDER.md): the new
  `lighttrack-mcpgen` crate with the file formats `lighttrack-mcp-inventory/1`,
  `lighttrack-mcp-plan/1` and `lighttrack-tool-catalog/1` (`ToolCatalog` in `lighttrack-core`), and
  `crates/mcpgen/templates/VERSIONS.toml`, the SDK versions generated servers pin, each with the URL
  it was read from and the date.
- **`lt mcp scan | plan | lint`**: inventory an OpenAPI 3.0/3.1 document (file, URL, or
  `--from-lighttrack` for the deployment's own `/openapi.json`), propose an MCP tool plan (credential
  and deprecated operations excluded, cursor paging, all four annotations set), and check an
  inventory, plan or tool catalog against the `MF-*` rules (exit 1 on any error).
- **Tool-call lane**: a spec target's `tools_file` offers the model a tool catalog (OpenAI `tools`,
  on `openai` / `openrouter` targets; refused by name elsewhere), a case's `expected` may be a JSON
  object of expected `calls` with per-argument constraints (`eq`, `in`, `regex`, `range`,
  `contains`, `present`, `any`), and the mechanical `tool_call` rubric kind grades `name`, `args`
  and `extra`. Cases may carry `id` and `holdout: true`; specs may carry `attempts` and `mutants`.
- **`lt mcp evals init | check`** and **`lt-runner spec check`**: lay out a tool-use suite from a
  catalog (slots per tool and confusable pair, negatives, a seeded holdout share), refuse one that
  is not ready (`MF-EVAL-*`, including `MF-EVAL-LEAK` for descriptions that quote the test), and
  mutation-test any spec with zero model calls (tool and JSON operators, a kill table, exit
  0 / 4 / 1, a `mutation` block in the gate report).
- **`lt-runner try`**: one budgeted try over a spec's dev cases (never its `holdout: true` cases),
  scored locally and never written to the API, with a compact verdict (confusions, argument misses,
  failing ids, cost) and an attempt ledger (`.lighttrack/attempts/<spec>.jsonl`,
  `lighttrack-attempt/1`) that claims `improved` only at `ALPHA / attempts`. The gate report gains a
  `tools` block (`by_tool`, `confusions`, `arg_misses`, `holdout_gap`) and the PR comment a
  **Tools:** line; run reports' per-case rows carry `tool` facts.
- **MCP tool calls (connector)**: an MCP server's OTel `tools/call` SERVER spans sent to
  `POST /v1/traces` become rows in a new `tool_calls` table (the `tool_calls` store surface; SQLite
  and Postgres, Firestore refuses with 501), never events, so they add no cost, usage or limit. The
  OTLP response gains `tool_calls_accepted` and per-result `kind`; `GET /v1/traces/{id}` gains
  `tool_calls[]`; new reads `GET /v1/tool-calls` (paged) and `GET /v1/tool-calls/stats` (per tool
  calls, errors, p50/p95), the read-only MCP tools `list_tool_calls` and `get_tool_call_stats`, and
  `lt mcp calls | report` (`report --benchmark` puts each tool's eval pass rate beside them).
  Captured arguments and results take the project's persistence policy and PII scrub.
- **`lt mcp new --lang ts`**: render a curated plan as a TypeScript MCP server (stdio,
  `@modelcontextprotocol/server` 2.5.0, zod v4 schemas that round-trip to the plan's JSON Schema,
  one file per tool, actionable `isError` results, the LightTrack connector with opt-in argument
  capture, a vitest suite through an in-memory client, `npm run catalog`), pinned from
  `VERSIONS.toml` and locked. New blocking CI lane `mcp templates (rendered servers)`
  (`test-mcp-templates`). The tool-call OTLP fixtures are now recorded from the rendered server and
  its client (`error_type: tool_error`, as the SDK writes it). The agent skill gains steps 3, 7 and 8
  and the `typescript` and `connector` references.
- **`lt mcp new --lang py`**: render a curated plan as a Python MCP server (`mcp` 2.3.0
  `MCPServer` over stdio, the plan's schemas published as written and enforced by a strict-argument
  middleware, actionable `isError` results, the LightTrack connector with opt-in capture, a pytest
  suite through the SDK's in-process client, `scripts/catalog.py`), direct dependencies pinned
  exactly from `VERSIONS.toml`. The `test-mcp-templates` lane now builds and tests both languages;
  a recorded Python export is a new OTLP fixture. The TypeScript suite's invalid-input case now
  stubs a working upstream, so it fails if validation is removed.
- **`lighttrack.otel_json.JsonSpanExporter`** in the Python client: a stdlib-only OpenTelemetry span
  exporter that speaks OTLP/HTTP JSON (the OTel Python exporters send protobuf, which LightTrack
  refuses). Re-exported as `lighttrack.JsonSpanExporter`; `docs/OTLP.md` shows it in place of the
  protobuf exporter.
- **The `lighttrack-mcp-builder` agent skill**, embedded in `lt` and written into a repository by
  `lt mcp skill install`.
  `lt mcp lint --catalog <raw tools/list> --write <file>` converts any server's catalog.

### Changed

- **Breaking: `POST /v1/calibrations/compute` no longer lets the caller pick the pass line of an
  overall verdict.** With `rubric_id` naming a stored rubric and no `dimension`, both sides are
  binarized at that rubric's own `threshold`; an explicit different `threshold` is now a 400 whose
  message begins `threshold_not_rubric`, unless `dry_run` is true. Omit `threshold` to migrate. A
  caller relying on the old behaviour was certifying a pass line the gate does not use (on the
  recorded issue-triage run: κ 0.593 at the rubric's 0.8, κ 0.697 at 0.9). Dimension computes and
  rubric ids with no stored row are unchanged. The response's `judge` and the recorded
  `CalibrationRecord.judge` are now the canonical `provider/model` key.

### Fixed

- **A benchmark naming a bare judge model finds its calibration.** `GET /v1/benchmarks/{id}/gate`,
  the promotion gate and `GET /v1/judges/trust` looked the judge up by the caller's exact string,
  while the runner records calibrations under `provider/model`; `judge_model: "claude-haiku-4-5"`
  therefore read `unknown` forever. The lookup now uses the canonical key (a bare name is
  `anthropic/<name>`) and still finds a record stored under the caller's own spelling.
- **A baseline judged by another instrument is not a baseline.** `lt-runner bench` in compare mode
  chose its previous comparable run by mode, target and dataset version only, so a run scored by a
  different judge or under a different rubric was paired with silently and a judge swap could read
  as a regression or hide one. The previous run must now also match on the recorded judge and
  rubric (a legacy run that recorded neither still matches). A skipped run adds a caveat beginning
  `baseline_instrument_changed:`; with no older run by the same instrument the target is
  `no_baseline` for that one run.

### Track residue (M32): outcomes, replay, case mining, the operate key, harness bench

One section per track so three parallel branches merge without interleaving. Decisions are
`D-residue-*` in `docs/DECISIONS.md`; the brief is `docs/design/M32-residue.md`.

**Added**

- **Key scope `operate`** (track residue, D52): the key an agent holds. `POST
  /v1/projects/:id/keys {"scopes": ["read","operate"]}` (or `lt keys create --scope read --scope
  operate`). `operate` combines only with `read`; any other combination is a 400.
- **Error code `ground_truth`** (HTTP 403): a key carrying `operate` called a route that writes
  ground truth. The routes are listed in `docs/API.md` ("Ground-truth routes") and marked
  `x-ground-truth: true` in `/openapi.json`. SDKs that `match` on error codes gain one string.
- `POST /v1/benchmarks/:id/enqueue` accepts `max_cost_usd`; the worker runs the job under
  `min(--max-cost, max_cost_usd)`. MCP tool `enqueue_benchmark` gains the argument.
- `lt-mcp`: `LIGHTTRACK_MCP_ALLOW_WRITES=operate` lists and runs only the tools an operate key may
  call. `1|true|yes|on` behave as before.
- **Outcome ledger** (track residue, D54, `docs/OUTCOMES.md`): `POST /v1/outcomes` records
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
- `lighttrack-api`: `LIGHTTRACK_OUTCOME_TRUST=report|gate`, default `report` (D55). Under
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
- **Traffic replay, judge-scored** (`docs/REPLAY.md`, D56): `lt-runner replay --project <p>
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
- **Queued replays** (D57): `POST /v1/replays` accepts `mode: "queue"` with `since`,
  `until`, `served`, `n`, `strategy`, `score_by`, `policy`, `system_prompt`, `aa`, `store_answers`
  and `max_cost_usd`, enqueues a **`replay_run`** job for `lt-runner serve` and returns it beside
  the registration. A project key must send `max_cost_usd`, may ask for at most 1000 requests and
  may not name an `http(s)` candidate. `GET /v1/replays/{id}` answers `{ pending: true, job, … }`
  until the run is recorded.
- Job kind `replay_run` (`POST /v1/jobs`, schedules, `lt-runner serve`).
- MCP write tool **`start_replay`** (listed under `LIGHTTRACK_MCP_ALLOW_WRITES=operate`).
- `GET /v1/replays` rows gain `aa` and `aa_floor`.
- **Mined case proposals** (`docs/BENCHMARK_FRAMEWORK.md`, "Mined cases"; D58): `lt-runner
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
- **Agent targets** (`docs/HARNESS_BENCH.md`, D59): a spec target `agent: { harness:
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
- **Agent target identity** (`docs/HARNESS_BENCH.md`, "Identity"; D60): an agent target's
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

- `POST /v1/benchmarks/:id/enqueue` moves from **admin** to **`operate`** (D53). The admin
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
- **Calibration's label statistics read human labels only** (this merge, contract §1.4/§1.5). The
  label-sprint κ, `GET /v1/benchmarks/{id}/corrected`, the judge forge's train and sealed halves
  and the label-session queue now partition labels with `LabelSource::Human` before pairing, the
  rule `POST /v1/calibrations/compute` already follows, so an outcome policy's derived labels never
  enter a human measurement. `GET /v1/judges/trust` and the gate look the outcome-sourced record up
  under the canonical judge key too, as they do the human one.

## [0.0.11] — 2026-12-14

A fix release cut mid-Lab: Lab #2's judge seat ran out on v0.0.10 and showed that a spent seat's
per-model limit went unrecognised and that `calibrate` kept calling it.

### Fixed

- **A spent seat's per-model limit is recognised.** `claude -p` says "You've hit your Fable limit ·
  resets 7pm" when one model's allowance is gone; the engine's spent-seat phrases did not match it,
  so it read as an ordinary failure. It now classifies as a spent seat (latched in compare runs).
- **`lt-runner calibrate` stops at a spent seat.** It kept calling the judge for every remaining
  item and labelled each failure "judge output unparseable"; the first spent-seat refusal now stops
  the remaining calls, nothing is recorded (a trust record over whichever items finished would
  describe no chosen set), `--report` is still written, and it exits non-zero.
- **The calibrate verdict names its real blocker.** An untrusted judge whose κ cleared the bar
  (too few pairs, one-sided classes) printed "κ 0.667 < bar 0.60"; it now prints the trust
  blockers, e.g. `insufficient_n`.

## [0.0.10] — 2026-12-14

The judge-evidence release: a rubric can give its judge domain knowledge (`context`), `calibrate
--repeat` measures how often the judge disagrees with itself, and the two runner defects Lab #1
found on a real run are fixed. Binaries now report their real version (they said 0.0.1).

### Added

- **Rubric judge context.** A rubric can carry `context` (domain knowledge such as an ownership
  map) on `POST /v1/projects/{id}/rubrics` and `POST /v1/rubrics/{id}/versions` (omitted inherits,
  `""` drops, blank is absent, over `MAX_RUBRIC_CONTEXT_CHARS` = 32,768 is a 400). The judge reads
  it once per call, fenced under `REFERENCE CONTEXT` before the input, never in the JSON schema; a
  rubric without it sends a byte-identical prompt. Stored on SQLite, Postgres (nullable
  `rubrics.context`) and Firestore; a replay by name with a different context is a 409. The
  viewer's opened case shows `Judge context · N KB`; MCP `create_rubric` and `lt rubrics version
  --file` pass it through. See `docs/BENCHMARK_FRAMEWORK.md` §3h.
- **`lt-runner calibrate --repeat N`** (2..=10) measures the judge's repeatability floor: every
  item is judged N times independently, and the share whose pass/fail verdict flipped is reported
  overall and per model-judged dimension (failed runs excluded and counted). κ still comes from the
  first run. The overall flip rate is stored as `evidence.repeatability` on the posted calibration
  record (range-checked by `POST /v1/calibrations`), shown as a **Flips** cell on the viewer's
  Judge page and as a `flips` line on `lt demo`'s Judge Card. See `docs/CALIBRATION.md`.
- `calibrate --report` gains `items`: one row per item (human, first-run judge score and pass,
  dimensions, reasoning, every run with `--repeat`, or the error).
- **Comparison page** [docs/compare](docs/compare/README.md): LightTrack beside Langfuse, Promptfoo,
  Phoenix, Opik, DeepEval, Helicone and Portkey, a capability matrix plus ownership and footprint,
  every cell footnoted (a repo path for LightTrack, a source URL and check date for the others), and
  where each tool is stronger. Generated from `docs/compare/matrix.json` by
  `scripts/compare/render.py`; `crates/core/tests/compare_guard.rs` fails the build if a cited repo
  path disappears, an outside claim loses its date, or a cell says a bare "No".
- Rubric dimension **`worst_case`** (`llm` only): the judge scores the worst moment of a multi-turn
  exchange, not its average, so one failing turn fails the dimension. One sentence on that
  dimension's prompt bullet; schema and aggregation unchanged. See `docs/BENCHMARK_FRAMEWORK.md` §3g.

### Fixed

- **Runner: a seat that refuses the model is latched on its first cell.** "not supported when
  using Codex with a ChatGPT account" (and `claude -p`'s "issue with the selected model") now
  classify as `Refused(model_unsupported)`, so the rest of that target's cells are counted as
  refused instead of attempted; and a breaker opened by terminal failures is no longer overridden
  back in when every breaker is open (a lone target stops after the threshold).
- **Runner: `--max-cost` charges money, not seat list price.** Calls on a subscription seat
  (`claude -p` on OAuth, `codex`) are tallied apart, pre-flight and live, and reported as `seat
  (list price) $X` beside `spend $Y` (`seat_list_usd` in the summary); API-key calls are charged
  as before and stored score costs are unchanged.
- `lt-runner calibrate --rubric-id` could not record its measurement under an admin key (dev mode
  included): it sent no project and the API answered 400 "project_id is required with an admin
  key", so `GET /v1/judges/trust` stayed `unknown`. It now records under the rubric's project.
- Every binary reported version `0.0.1` (the workspace version was never bumped); it now reports
  the release.
- `lt-runner score-traces` treated a trace as already scored when a verdict carried the same rubric
  **name**, so a new rubric version (`POST /v1/rubrics/:id/versions`, same name, new id) judged
  nothing on traces the old version had scored. It now matches on the verdict's `rubric_id`. A
  verdict that cites no id still covers by name.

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
