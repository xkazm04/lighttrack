# LightTrack — Roadmap

Evolved daily. Checked items are done; the rest is the plan we agreed on.

## Phase 0 — Scaffold ✅ (today)
- [x] Repo, workspace, docs, decisions log
- [x] `core`: normalized `LlmEvent`, `PriceBook` + cost calc, `LimitRule` eval, scoring/benchmark types
- [x] SQLite + BigQuery DDL, `pricing.json`
- [x] `cargo build` green for the whole workspace

## Phase 1 — Ingest → query (local, SQLite) ✅
- [x] `Store` trait + SQLite backend (`rusqlite`, bundled)
- [x] `api`: `POST /v1/events` (normalize + compute cost + write), `GET /v1/events`, `GET /v1/costs`
- [x] Verify: synthetic traffic from 3 fake "apps", cost rollups confirmed against the running server
- [x] Project + API-key model; `dev` (relaxed) vs `enforced` auth  → done in Phase 2
- [x] Client ingestion SDKs (`clients/`): **Python**, **TypeScript**, **Rust** — thin fire-and-forget
      libraries that wrap OpenAI/Anthropic/Gemini results and POST to `/v1/events` (non-blocking,
      best-effort, env-configured). Python = stdlib-only background thread; TS = global `fetch`, zero
      deps; Rust = standalone crate reusing `lighttrack-core::LlmEvent` (no payload drift). *Verified
      live:* all three ingested into a running API (13 events; provider/model/cost correct).

## Phase 2 — Projects, keys, limits ✅
- [x] CRUD for projects, API keys (salted-hash), limit rules (via `lt` CLI + API)
- [x] Rolling-window usage + limit evaluation on ingest (cost/calls/tokens × hour/day/month)
- [x] `GET /v1/limits/status` throttle flag; breaches surfaced in the ingest response
- [x] Ingest admission control: `throttle`/`block` breaches reject the event with 429 atomically
      (check-then-insert in one store step — concurrent bursts can't race past the cap)
- [x] `dev` vs `enforced` auth (admin key + per-project keys); verified 401/403 boundaries
- [x] `lt` CLI (projects/keys/limits/costs/events) — verified against the enforced server
- [x] Inline breach alerts: server-side `[ALERT]` log + **delivery to webhook / ntfy** on breach
      (`LIGHTTRACK_ALERT_WEBHOOK` / `_NTFY` / `_COOLDOWN_SECS`). Best-effort, off the request path
      (spawned task), deduped per (project, metric, window) by a cooldown. Webhook payload carries
      `text` (Slack) + `content` (Discord) + structured `breach`. See `docs/ALERTS.md`. *Verified live:*
      3 breaching ingests → exactly 1 webhook + 1 ntfy delivered (dedup). Pub/Sub fan-out is Phase 5.

## Phase 3 — Scoring engine ✅ (benchmarks landed in 3.5/3.6 below)
- [x] `engine` crate: `claude -p --output-format json --model <m> --json-schema <JudgeVerdict>`
      (stdin=null; structured_output with result-text JSON fallback); parses verdict + `total_cost_usd`
- [x] Structured-output enforcement on **all** providers (claude `--json-schema`, OpenAI
      `response_format:json_schema`, Gemini `responseSchema`) with a schema-less prose fallback; one
      repair re-ask on unparseable output before dropping a sample; typed transient errors retried with
      backoff (429/5xx/timeout); empty completion distinguished from parse failure
- [x] Bounded concurrency: `lt-runner --jobs N` (default 4) parallelizes bench cases, compare
      `(target,case)` cells, score events, and calibrate items via `std::thread::scope` (engine stays
      sync). Ordered aggregation keeps `--jobs 1` byte-identical; the engine's k-sample self-consistency
      loop is likewise parallelizable and unit-tested against the sequential aggregate
- [x] Pairwise preference judging: `bench --pairwise` (compare mode) round-robins order-debiased A-vs-B
      judgements across targets per case — each pair judged twice with A/B swapped, disagreement ⇒ Tie
      (position bias flagged) — and prints a win/loss/tie matrix + win-rate ranking alongside the
      per-target table; per-pair judge cost folds into run totals. (No Elo/Bradley-Terry, no UI.)
- [x] `runner` (`lt-runner`): `score` (judge recent events) + `score-text` (ad-hoc); posts to `/v1/scores`;
      Windows `claude.exe` auto-resolution; `--bare` option for cheap judging
- [x] `api`: `POST/GET /v1/scores`, `GET /v1/events/:id`
- [x] Verified live: Haiku judge scored a correct answer 1.0/pass and a wrong answer 0.0/fail,
      scores persisted with judge cost
- [x] `BenchmarkDefinition` + run + scorecard + regression baseline  → see Phase 3.5
- [x] Scheduled online sampling of live events: `lt-runner schedule --project <id> [--interval s |
      --once] [--n N --name-prefix p --llm-scrub]` periodically samples recent events → scrubs PII →
      freezes a dataset. Idempotent (dataset named after the newest sampled event; idle cycles skip,
      even across `--once` runs), so it works as a daemon or under OS cron / systemd / Task Scheduler /
      Cloud Scheduler (see `docs/SCHEDULING.md`). *Verified live:* build → skip-when-idle → rebuild on
      new traffic, 2 distinct datasets, PII redacted.

## Phase 3.5 — Benchmarks ✅
- [x] `core`: `BenchmarkCase` + inline `dataset` on `Benchmark`; serde defaults on `Benchmark`/`BenchmarkRun`
- [x] `store`: create/get/list benchmarks + create/list runs (dataset stored inline as JSON)
- [x] `api`: `POST/GET /v1/projects/:id/benchmarks`, `GET /v1/benchmarks/:id`, `GET /v1/benchmarks/:id/runs`, `POST /v1/benchmark-runs`
- [x] `engine`: `build_eval_prompt` (rubric + optional reference answer)
- [x] `runner`: `lt-runner bench --benchmark <id>` — judge each case, aggregate mean/pass-rate/cost, compare to baseline, record a run + per-case scores
- [x] `mcp`: `list_benchmarks`, `get_benchmark_runs` tools
- [x] Verified live: 3-case `capitals-qa` (2 correct, 1 wrong) → mean 0.667, `regressed` vs 0.9 baseline; run + 3 scores stored; surfaced via MCP

## Phase 3.6 — Benchmark framework hardening (design: docs/BENCHMARK_FRAMEWORK.md)
- [x] 3.6a Cost foundation: DB-backed `model_prices` (seeded with official 2026-05-31 rates) +
      `GET /v1/prices` + `PUT /v1/prices/:provider/:model` (live hot-swap, no restart); judge latency +
      tokens captured in the engine; runs record p50/p95 latency, total tokens, cost.
      *Verified:* live price update $1→$2 mid-run; run stored p50=8511ms, tokens=123742.
- [x] **Prompt-length tiers + batch/flex pricing**: variant price rows (`<model>@in>N`,
      `<model>@batch`, `<model>@flex`) resolved in `core::PriceBook` by input size / call mode
      (`metadata.pricing_mode` or a `batch`/`flex` tag). No schema/Store change — managed via the same
      `PUT /v1/prices`. See `docs/PRICING.md`. *Verified live:* tier below/above 200k (0.125 vs 0.75),
      batch via tag and via metadata (6.25 vs standard 12.5).
- [x] 3.6b Datasets from real events + hybrid anonymization: `anon` crate (regex PII scrubber →
      typed placeholders); `datasets`/`dataset_items` tables + API (`POST/GET /v1/projects/:id/datasets`,
      `GET /v1/datasets/:id`, `POST/GET /v1/datasets/:id/items`, `POST /v1/datasets/:id/freeze`);
      `lt-runner dataset build --from events --project --n [--llm-scrub]` (regex always, optional
      `claude -p` pass for names/free-text); benchmarks can run a stored dataset via `dataset_ref`.
      *Verified:* 2 PII events → frozen dataset, 9 redactions (EMAIL/PHONE/CC/IP/IBAN/SSN/SECRET), no
      raw PII; frozen→409; benchmark resolved cases from the dataset and scored them.
- [x] 3.6c Golden-standard rubric methodology: `rubrics` (weighted anchored dimensions + gating floors,
      pass threshold) + API CRUD; engine builds a per-dimension JSON schema (RCAF prompt, verbosity/
      self-preference guards) and computes weighted overall + pass itself; self-consistency (`--samples`
      k-vote agreement); `lt-runner bench` rubric mode → per-dimension scorecard + run `report`
      (dimension means, weakest dimension, failing-case clustering, recommendations, optional `--heal`
      LLM paragraph). *Verified:* good answer 1.0/pass, fragmented answer 0.56/fail (completeness 0.35),
      weakest=completeness, report + recommendations stored.
- [x] 3.6d Async benchmark job queue: `jobs` table (queued→running→done/failed, attempts/retry,
      stale-claim recovery, progress/result) + `core::Job`; API `POST /v1/benchmarks/:id/enqueue`
      (returns immediately), `GET /v1/jobs[/:id]`, worker endpoints `POST /v1/jobs/claim|:id/progress|:id/finish`;
      `lt-runner serve [--once --interval --stale-secs]` claims→runs→finishes with retry up to max_attempts.
      *Verified:* enqueue returned instantly while ingest kept serving; worker ran the bench and marked the
      job `done` with a result; run persisted.
- [x] 3.6e Multi-provider/multi-prompt generation: `core::BenchTarget` (provider+model+system-prompt
      variant, stored inline in the benchmark `target` field); `engine::generate` (Claude via `claude -p`
      with target model + `--append-system-prompt`; OpenAI/Gemini return a clear "needs HTTPS adapter +
      key" error until enabled); `lt-runner bench` compare mode generates per target, judges with a fixed
      judge (rubric or freeform), records a run per target, prints a quality × cost × latency table + best.
      *Verified:* concise vs verbose Claude prompt variants (1.0 vs 0.5 on a concision rubric), OpenAI
      target skipped gracefully without a key. **Phase 3.6 benchmark framework complete.**

## Provider generation adapters (post-3.6) ✅
- [x] **Gemini** (`generativelanguage … :generateContent`) + **OpenAI** (`/v1/chat/completions`) generation
      live in `engine::generate` via reqwest (rustls; OS trust roots via rustls-platform-verifier). Keys loaded from `.env`
      (dotenvy): `GEMINI_API_KEY` / `OPENAI_API_KEY`; generation cost priced from the DB price book by tokens.
      *Verified live:* 3-way compare (claude-haiku / gemini-2.5-flash / gpt-4o-mini) — all correct on a
      capital-of-France case; gemini fastest (744ms), gpt-4o-mini cheapest gen ($0.00001).
- [x] **Provider-configurable judge**: `judge_model` accepts `[provider/]model` (e.g. `google/gemini-2.5-flash`,
      `openai/gpt-4o-mini`; bare name ⇒ anthropic/`claude -p`). The judge is now just a structured
      generation parsed via `generate()`, so any provider can judge (mitigating self-preference vs the
      generator family). Judge cost priced from the DB book when the provider returns no $.
      *Verified live:* same answer judged by Gemini and by OpenAI (both 1.0/pass, judge cost priced).

## Gateway — one wrapper for local apps ✅ (2026-09-15, design: docs/GATEWAY.md)
- [x] `lt-gateway` (`crates/gateway`): OpenAI-compatible `POST /v1/chat/completions` on loopback,
      over the engine's provider dispatch (so `claude -p` and `codex exec` on subscription seats, plus the
      HTTP providers). `model` is a **use-case route** from `gateway.toml` or a literal
      `provider/model[@effort]`. JSON schemas travel through the engine's enforcement path.
- [x] **Seat failover**: each failure is classified as exhausted / transient / terminal; an exhausted
      seat is held out (`cooldown_secs` or the provider's retry-after) so following calls skip straight to
      the fallback — the seamless-resume case. A fallback on the same seat is refused at config load.
- [x] **Honest telemetry**: one event per attempt, all on one `trace_id` — the failed primary as an
      `error` row (`provider_failed`, `failure_class: transient`), the answer tagged `fell_back`.
- [x] **Pre-spend admission** from `/v1/limits/status` (cached 10s, fail-open).
- [x] `/gateway-onboard <app> <use-case>` skill: difficulty-graded corpus → a ladder per seat →
      cheapest config per seat that clears the hard tier → route + fallback written from the scorecard →
      failover drill via `X-LightTrack-Simulate` (dev flag only).
- [x] **Native multi-turn + tool passthrough** (2026-09-15): the engine's input is now a `ChatRequest`
      (system + turns + tools; `engine::generate_chat`). OpenAI-shaped providers (`openai`, `openrouter`)
      take the message array and caller tools verbatim and answer with `tool_calls`; Gemini and the
      Anthropic API take plain turns natively; the CLIs get one rendered prompt and refuse tools — an
      error before the request, never a silent flatten. A tool request on a route is checked against
      every target in the chain up front. Verified live: a two-round `get_weather` tool conversation
      through OpenRouter, a rendered three-turn conversation through `claude -p`.
- [x] **Streaming** (2026-09-15): `stream: true` delivers the finished answer as `chat.completion.chunk`
      SSE events (role, whitespace-split content, finish, a trailing usage chunk with the `lighttrack`
      block). Delivery only — nothing arrives before the model is done.
- [ ] Upstream streaming for the HTTP providers (token-by-token), and Gemini/Anthropic tool translation.

## Judge calibration (post-3.6) ✅
- [x] `core::calibration` — pure agreement math (Cohen's κ on pass/fail, Pearson, MAE/RMSE, judge-vs-human
      bias, trust verdict vs a κ bar); unit-tested (perfect/total-disagreement/bias/empty).
- [x] `lt-runner calibrate --file <jsonl|json> --rubric "<criteria>" | --rubric-id <id>
      [--threshold 0.7 --kappa-bar 0.6 --samples k --report out.json]` — re-judges each human-labeled
      `{input, output, human_score}` and reports per-item agreement + aggregate κ/correlation. Judge-only,
      self-contained (no Store/schema/API changes — works against the existing judge engine).
      `config/calibration.example.jsonl` ships as a starter set.
- [x] *Verified live (Haiku judge, 8 items):* κ=0.750 (TRUSTED), pearson=0.985, MAE=0.037, bias=+0.037;
      the lone miss correctly flagged the judge under-penalizing a verbose-but-correct answer vs the human.

## Phase 4 — MCP ✅
- [x] `mcp` (`lt-mcp`): hand-rolled JSON-RPC 2.0 stdio server (no SDK); thin HTTP client of the API
- [x] Tools: `list_projects`, `get_cost_summary`, `query_events`, `get_limit_status`, `list_scores`
- [x] Verified via a real JSON-RPC session (initialize → tools/list → tools/call returning live data)
- [x] `.mcp.json` committed for project-scoped registration in Claude Code
- [x] Benchmark read tools (`list_benchmarks`, `get_benchmark_runs`) added in Phase 3.5
- [x] **Expanded** (commit 088b77c): modularized (`client`/`rpc`/`read`/`write`/`tools` + wiring `main`).
      Writes are OFF by default, gated behind `LIGHTTRACK_MCP_ALLOW_WRITES` atop the API's admin checks;
      key-minting deliberately not exposed. Fulfils D5 ("trigger benchmarks"). Verified: read-only
      hides/blocks writes; write mode runs the full create→freeze→benchmark→enqueue→poll loop;
      frozen-dataset writes still return 409 via the API.
- [x] **Current tool catalog** — no longer counted by hand. The catalog is generated from
      `crates/contract` (M15), and **[docs/API.md](API.md)** is the generated matrix: every endpoint,
      the capability it needs, and the MCP tool / `lt` verb / renderer that reaches it, with the
      counts at the top. A test regenerates it and fails when the checked-in copy is stale, and a
      second test pins the tool-name set so a rename cannot slip past. The hand-kept numbers this
      bullet used to carry (28 read, 15 write) were wrong by 15 and 6 respectively when they were
      replaced — which is the argument for generating them.

## Phase 5 — Packaging & multicloud (design: docs/PACKAGING.md)
Reframed from "GCP cloud move" to portable, multi-DB/multicloud: one image + one
`LIGHTTRACK_DATABASE_URL` DSN; `Store`-trait adapters; tiered deploy (compose → Terraform → Helm).
- [x] 5a **Postgres backend** (`lighttrack-store-pg`, sqlx): `claim_job` via
      `FOR UPDATE SKIP LOCKED`. Selected by `LIGHTTRACK_DATABASE_URL=postgres://…`. Verified vs PG 16.
- [x] **Firestore backend** (`lighttrack-store-firestore`, REST-over-reqwest): modular
      (rest/codec + per-domain). `LIGHTTRACK_DATABASE_URL=firestore://<project>`. See `docs/FIRESTORE.md`.
- **Parity is a matrix, not a checkbox.** "Full `Store` parity" used to be claimed here for both
      backends and was not true of either; what each one serves is now declared by the backend itself
      and generated into **`docs/PARITY.md`**, with every undeclared surface refusing (501) and the
      conformance suite asserting that refusal. Read that table rather than a prose claim here.
- [x] 5b **Containerize → GHCR**: multi-stage `deploy/docker/Dockerfile` (all 4 bins), compose, buildx
      CI. Published **public** at `ghcr.io/xkazm04/lighttrack` — anonymously pullable, linux/amd64 +
      linux/arm64, one tag per release (currently through `v0.0.6`) plus a moving `:latest`. The image
      bundles all three store backends (the `api` crate depends on them unconditionally — no features).
- [x] 5f **Binary installers + dashboards**: cargo-dist config + `deploy/install.{sh,ps1}`; Grafana
      dashboard over Postgres (`dashboards/grafana`, `docker-compose.postgres.yml`).
- [~] 5d/5e **Helm chart + GCP/Azure Terraform modules** (`deploy/helm`, `deploy/terraform/modules`):
      scaffolded; **unverified** (no helm/terraform locally, no real cloud creds applied yet).
- [x] **Store-conformance tests** across backends: the shared suite (`lighttrack_store::conformance`)
      is wired up as `crates/store-pg/tests/conformance.rs` (+ `received_at.rs`) and
      `crates/store-firestore/tests/conformance.rs`. Both are **env-gated** — they skip as a no-op
      unless `LIGHTTRACK_TEST_DATABASE_URL` / `LIGHTTRACK_TEST_FIRESTORE` (+ `FIRESTORE_EMULATOR_HOST`)
      is set, so CI without a database/emulator stays green. Caveat: that gating means a default
      `cargo test` exercises **neither** backend — pg has no in-crate unit tests at all, firestore has 4
      (codec/revenue). Coverage is opt-in, not automatic.
- [x] **Postgres validated on real cloud Postgres**: the `store-pg` backend runs on Neon and carries
      production traffic (see CLAUDE.md). Supabase not separately exercised.
- [x] **Postgres-capable public image**: done — see 5b above.
- [ ] Remaining: apply Helm/TF with real GCP+Azure creds; AWS App Runner TF module; neutral
      Queue/Blob/Secrets/Notifier adapters (5c); Pub/Sub queue + Cloud Scheduler; optional BigQuery
      analytical sink (Looker Studio); enforce auth + TLS termination in the cloud deploy.

## Path to #1 for small teams (2026-12-13, strategy: private doc; evidence: docs/LAB.md)
Wedge: the independent eval tool that proves its judge. Launch gate: all four DX packages plus a
public Lab run on released bytes.
- [x] `lt init` / `lt demo` / `lt doctor`; loopback zero-config boot; README 3-command quickstart
- [x] Public evidence case `cases/issue-triage` + Lab #1 (κ 0.572, judge untrusted, published)
- [ ] Publish everywhere: PyPI / npm / crates.io SDKs, Homebrew / Scoop binaries
- [x] Rename `actions/` (the relay prompt library) to `relay-actions/`, with a fallback for existing devices
- [x] GitHub Action eval gate with PR scorecard (`action.yml`, `bench --spec`, committed baselines) - usable from the next release tag
- [x] Local read-only web viewer: runs, run-to-run diff, matrix, Judge Card - `/ui/` and `lt ui`,
      docs/VIEWER.md, D29 (2026-12-14)
- [x] Comparison page (`docs/compare/`), 2026-12-14: one cited matrix against seven tools, held by a build guard
- [x] README first screen + viewer GIF (2026-12-15)
- [x] Runner: store candidate text with each score (`detail.candidate`, capped at 8192 chars;
      `--no-store-answers` opts out) (2026-12-14)
- [x] Runner: latch a seat refusal; cost guard that knows seat calls from paid ones (both found by
      Lab #1; v0.0.10)
- [x] Rubric judge `context` and `calibrate --repeat` (judge repeatability floor), v0.0.10
- [x] Runner: the cost guard counts seat calls and paid calls apart, and `--max-cost` binds paid
      spend only; `bench --plan` prints both columns (2026-12-14, D35). Merged with the v0.0.10
      guard above into one classifier, `lighttrack_engine::Routing`.
- [x] Calibration track (2026-12-14, D30 to D36): every paired verdict states the
      smallest drop it could detect, and `bench --plan` predicts it before the run; trust carries a
      95% interval on κ; label sessions and `lt labels sprint` (a blind queue the server samples and
      stops); corrected pass rate (`lt benchmarks corrected`); judge forge over a split of the
      labels (`lt judges forge` for pass lines, `lt-runner judge-forge` for another judge), which
      certifies nothing. docs/CALIBRATION.md, docs/CI_GATE.md.
- [x] Lab #2 on a released build (2026-12-15): the judge passed its bar only while it could see half of
      the label (κ 0.80 → 0.43 blind); the SIG map made no measurable difference. See docs/LAB.md
- [x] `calibrate`: score a rule with no model beside the judge and warn when the judge does no better;
      rubric `hide_expected` (Lab #2; v0.0.13)
- [ ] Spec files: accept a rubric's `context` (`hide_expected` is accepted, `context` is still refused)
- [ ] Price book: entries for claude-fable-5-2 and gpt-5.6-sol (Lab #2)
- [ ] Launch

## Track residue (M32): what the traffic already knows (2026-12-14)
Brief: `docs/design/M32-residue.md`. Decisions: `D52..60` in `docs/DECISIONS.md` (all
confirmed by the owner, 2026-12-15). Five features, ten milestones (R0-R9), one branch.
- [x] R0 **Operate key**: scope `operate` (combines only with `read`), the ground-truth guard (403
      `ground_truth` on every route that writes labels, calibrations, policies, baselines),
      `enqueue_benchmark` under `operate` with a required `max_cost_usd`,
      `LIGHTTRACK_MCP_ALLOW_WRITES=operate`.
- [x] R1 **Outcome ledger**: `POST/GET /v1/outcomes` with an ingest key, `lt outcomes`, SDK
      `outcome()` in three clients, SQLite + Postgres (Firestore answers 501). `docs/OUTCOMES.md`.
- [x] R2 **Outcome policies, derived labels, outcome-sourced judge trust** (reported; gates only
      under `LIGHTTRACK_OUTCOME_TRUST=gate`).
- [x] R3 **Case statistics**: `separating | hard | saturated` per case, `judge_check`, and the
      retire half of `spec propose`.
- [x] R4 **Traffic replay, judge-scored**: `lt-runner replay`, `POST/GET /v1/replays`.
      `docs/REPLAY.md`.
- [x] R5 **Replay, outcome-scored**: reference scoring with no judge call, exact McNemar, the A/A
      floor, `--gate`, queue mode and the `start_replay` tool.
- [x] R6 **Mined cases**: `spec propose` fills `add` with proofs, `spec apply`, `spec explain`,
      event-sourced cases.
- [x] R7 **Targeted re-run** (`bench --cases`) and the `why-red`, `replay-my-change`,
      `propose-cases` prompts.
- [x] R8 **Agent targets**: a coding harness run on a task in a throwaway worktree, its patch
      checked in the sandbox. `docs/HARNESS_BENCH.md`.
- [x] R9 **Config identity and `not_run`**: an agent target keyed by a digest of its config files
      (an edited config has no inherited baseline), A/B by `config_ref`, and a spent seat reported
      as cells not run instead of failed.
- [ ] Not verified: the real `claude` harness on the example tasks (every test and the docker run
      used a fake harness; a real run spends a seat); the Postgres conformance for the two new
      tables on a live server (no project-owned server was reachable); `--sandbox contree` for an
      agent target.
- [ ] Deferred: a second harness and seat-window scheduling; tasks mined from merged changes
      (`spec propose --from git`); the Action gate on instruction-file pull requests; a gate on
      config A against config B, and the "detects drops of N points" line (calibration's power
      function); a hermetic agent run; queued agent runs; `tool_call:` outcome subjects; the
      outcome ledger on Firestore; excluding ordinary partial runs from the paired baseline
      (a hole that predates the track).

## MCP builder (mcp-forge track, 2026-12-14; docs/MCP_BUILDER.md)
Build an MCP server and prove models pick its tools, with no human labels.
- [x] M1 `lt mcp scan | plan | lint`: OpenAPI inventory, tool plan, `MF-*` rules
- [x] M2 tool-call lane: `tools_file`, structured `expected`, the `tool_call` rubric kind
- [x] M3 `lt mcp evals init | check`, `lt-runner spec check` (mutation testing), the agent skill
- [x] M4 `lt-runner try` with an attempt ledger; the gate report's `tools` block
- [x] M5 connector: MCP `tools/call` spans to a `tool_calls` table, `lt mcp calls | report`
      (`report --benchmark`, an M10 item, landed with it)
- [x] M6 TypeScript template, `lt mcp new --lang ts`, recorded OTLP fixtures, Inspector smoke
- [x] M7 Python template (`lt mcp new --lang py`) and `JsonSpanExporter` for the Python client
- [x] M8 lane 2, "results are right": the `/eval` harness in both templates, `part: result`,
      `answer_correct`, the destructive-as-intent rule (D61-D63)
- [x] M9 streamable HTTP and an OAuth 2.1 resource server in both templates (RFC 9728 metadata,
      audience check, `MF-SEC-02` enforced at startup and in the lint; D64-D66)
- [x] M10: the deferred tail, one commit each
  - [x] `/ui/tools`: production beside the eval, one reading per tool (D67)
  - [x] `spec check --from-run`: break the answers a real run passed (D68)
  - [x] the case-admission lock: `spec admit` and `fixes` (D69)
  - [x] `spec_blind`: a pass on a suite that declares `mutants:` and is blind is unverified (D70)
  - [x] Anthropic tool translation: the tool lane and the gateway on the Messages API (D71)
  - [x] a plugin marketplace entry: the skill with `lt-mcp`, a file only, nothing published (D72)

## Failure modes, screened trace judging, fair cases (M34) (2026-12-28)
Brief: `docs/design/M34-failure-modes-and-trace-screening.md`. Decisions: `D74..D82` in `docs/DECISIONS.md`.
  - [x] judge the whole trace; screen every trace first; a hard budget with a random slice
  - [x] failure-mode lists: propose, freeze, tag, count, over the CLI and MCP
  - [x] `spec fairness`: too easy, out of reach, suspect
  - [x] measured on a public dataset (Lab #3)
  - [x] the judge on outcomes alone, on unread runs; the free rules tried again and removed (Lab #4)
  - [ ] `spec admit --samples` still pins its repeated draws to temperature 0
  - [ ] unknown query parameters are ignored on every route

## Parallelism & scale targets
- Expected: 5–10 apps × 10–100 calls/hour ≈ ≤1k calls/hr. `api` handles ingest concurrently (async axum);
  batched writes to the Store. Comfortably inside every GCP free-tier ceiling.
