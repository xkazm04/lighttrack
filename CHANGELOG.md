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
- **The compare cost guard counts seat calls and paid calls apart.** A call a subscription seat
  answers (`claude -p` with no `ANTHROPIC_API_KEY`, the Codex CLI) is no longer spend:
  `--max-cost` is compared with paid dollars only, at pre-flight and during the run, so a matrix on
  seats is not halted by its list price. The pre-flight line, `bench --plan` and the leaderboard
  name the seat share. **Changed meaning:** `budget_spent_usd` on a run report and `spend_usd` on
  the matrix summary are now paid spend only; the list price of seat calls is in the new
  `budget_seat_usd` and `seat_usd`. A run's `cost_usd` is unchanged. DECISIONS D-calibration-6.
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
- **Comparison page** [docs/compare](docs/compare/README.md): LightTrack beside Langfuse, Promptfoo,
  Phoenix, Opik, DeepEval, Helicone and Portkey, a capability matrix plus ownership and footprint,
  every cell footnoted (a repo path for LightTrack, a source URL and check date for the others), and
  where each tool is stronger. Generated from `docs/compare/matrix.json` by
  `scripts/compare/render.py`; `crates/core/tests/compare_guard.rs` fails the build if a cited repo
  path disappears, an outside claim loses its date, or a cell says a bare "No".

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
