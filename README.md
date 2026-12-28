<p align="center">
  <img src="logo.png" alt="LightTrack" width="160">
</p>

<h1 align="center">LightTrack</h1>

**The independent LLM eval tool that proves its judge.** One binary, your disk, no telemetry. Score
your app's LLM calls with an LLM-as-judge, gate releases in CI on a real confidence interval, and see
— as a number the server computes, not a claim — how often the judge agrees with humans.

```bash
curl -fsSL https://raw.githubusercontent.com/xkazm04/lighttrack/main/deploy/install.sh | sh   # or install.ps1 on Windows
lighttrack-api &          # SQLite in ./data, dev mode, http://127.0.0.1:8787
lt demo                   # a recorded model comparison + two Judge Cards, no API key, no model calls
lt ui                     # open the read-only web viewer at http://127.0.0.1:8787/ui/
```

![The LightTrack web viewer: a model matrix, one model's cases, and a Judge Card marked Untrusted](docs/assets/viewer.gif)

*What `lt demo` puts in the viewer: four models triaging 72 real kubernetes issues, one model's cases,
then the judge's own report card. Notice the last frame: this judge agrees with the project's
maintainers at κ 0.43, below the 0.60 bar, so LightTrack marks it **Untrusted**, and warns that comparing
one field, with no model, does better.*

**We caught our own judge reading the answer key.** In [Lab #2](docs/LAB.md) that judge first scored κ
0.80 and passed. Its prompt had been showing it half of the answer; with that hidden, the same judge on
the same 288 answers fell to 0.43. LightTrack now checks for this on your judges too: every calibration
also scores the best simple rule, with no model, on the same labels, and warns when the judge does no
better. The verdicts behind both numbers are in this repository, and `lt demo` has your own server
recompute the 0.43.

**Why it exists:** in 2026 most LLM observability tools were acquired by larger vendors. LightTrack is
dual MIT/Apache, runs as one container on **SQLite, Postgres or Firestore**, gives you raw SQL over
every row, and acts on its judge's track record: a regression reported by a judge that has not earned
trust exits `4 unverified`, not `3 regressed`.

## Where to go next

| If you are… | Read | What is there |
| --- | --- | --- |
| Deciding whether to try it | [The Lab](docs/LAB.md) | Four public runs. Two on 108 real kubernetes issues: each model's accuracy against the maintainers, the judge's κ with and without the answer in view, what went wrong. Two on recorded agent runs: which ones a judge should read, and whether it is right about how they ended. How to check every number |
| | [How it compares](docs/compare/README.md) | Langfuse, Promptfoo, Phoenix, Opik, DeepEval, Helicone and Portkey cell by cell with sources; who owns each; where each is stronger; where LightTrack is weaker |
| Installing it | [Install](#install), [deploy/](deploy/README.md) | Container, prebuilt binaries, from source; Compose, Helm and Terraform; production notes |
| Adding it to an app | [First event](#your-first-tracked-event), [SDKs](#supported-tooling-to-integrate-with), [OTLP](docs/OTLP.md), [Gateway](docs/GATEWAY.md) | `lt init` and `lt doctor`; Python, TypeScript and Rust clients; OpenTelemetry GenAI spans; a local endpoint over Claude and Codex seats |
| Gating pull requests | [CI gate](docs/CI_GATE.md), [example](examples/eval-gate/) | The GitHub Action (no server needed), the spec file, committed per-case baselines, exit codes, the PR comment |
| Proving a judge | [Calibration](docs/CALIBRATION.md) | Human labels, Cohen's κ and the trust bar, whether a rule with no model does as well, how often a judge disagrees with itself, drift alerts |
| Designing evals | [Benchmark framework](docs/BENCHMARK_FRAMEWORK.md) | Datasets, multi-model comparison, deterministic checks, sandboxed and grounded dimensions, judge context, choosing a judge |
| Learning from real traffic | [Trace judging](docs/TRACE_JUDGING.md), [Outcomes](docs/OUTCOMES.md), [Replay](docs/REPLAY.md) | Judging whole agent runs, with a cap on how many the judge reads; labels derived from what people did with an answer; replaying recorded calls against a candidate model |
| Building or testing agents | [MCP server](#use-from-claude-code-mcp), [MCP builder](docs/MCP_BUILDER.md), [Harness bench](docs/HARNESS_BENCH.md) (experimental) | LightTrack's tools inside Claude Code; building and evaluating your own MCP server; scoring a coding agent's patches |
| Reading results | [Viewer](docs/VIEWER.md), [Alerts](docs/ALERTS.md) | The matrix, run-to-run diff, each case's answer, the Judge page; alert kinds and delivery |
| Running it in production | [Architecture](docs/ARCHITECTURE.md), [Packaging](docs/PACKAGING.md), [Pricing](docs/PRICING.md), [API](docs/API.md) | Data flow and storage parity, multi-database and multicloud deployment, the price book, every endpoint |
| Contributing | [CONTRIBUTING](CONTRIBUTING.md), [Code of conduct](CODE_OF_CONDUCT.md), [Roadmap](docs/ROADMAP.md), [Decisions](docs/DECISIONS.md) | Build, test and the gates; what is next; why things are the way they are |

## What it does
- **Track** LLM calls from your apps via drop-in **Python / TypeScript / Rust** SDKs — across
  **OpenAI, Anthropic, and Google (Gemini)**.
- **Cost** accounting per call / model / project, from a maintained, DB-backed price book.
- **Profit** per customer / product — net **revenue** (Stripe/Polar webhooks, or `lt-runner billing
  sync`) against LLM cost to surface unprofitable users (`GET /v1/margin`, `lt margin`,
  `/lighttrack:margin-report`).
- **Limits** per project (cost, calls, tokens over hour/day/month) that incoming traffic can trip →
  alerts + an advisory throttle flag apps/MCP can read.
- **Score & benchmark** traces with an LLM-as-judge run through `claude -p` (structured
  `--json-schema` verdicts); generate candidate outputs from OpenAI / Gemini / Anthropic.
- **Collective model intelligence** — opt in to publish a **k-anonymized digest** of your benchmark
  scorecards (aggregate quality/cost/latency per model × task type — no prompts, no ids, no customer
  data) to a shared hub, and read back a leaderboard built from other operators' *real* tasks.
- **Notify** on limit breaches and score regressions.
- **Visualize** in the built-in read-only **[web viewer](docs/VIEWER.md)** at `/ui/` (runs,
  run-to-run diff, Judge Card), and with a provisioned **Grafana** dashboard over the Postgres store.
- **Query from agents** via a built-in **MCP server** — rendered tables + slash-command workflows in
  Claude Code (or any MCP client).

## Your first tracked event

Two commands, no signup, no config. This is the whole loop — send a call, get it back priced.

```bash
lighttrack-api            # from the install line above; binds 127.0.0.1:8787, SQLite in ./data

curl -X POST localhost:8787/v1/events -H 'content-type: application/json' \
  -d '{"provider":"openai","model":"gpt-4o-mini","operation":"chat","status":"success",
       "usage":{"input":1000,"output":500}}'
# -> {"id":"…","project_id":"default","cost_usd":0.00045,…}   cost priced server-side

curl 'localhost:8787/v1/events?limit=1'
```

That `cost_usd` came from the DB-backed price book, not from you — which is the point. A fresh
instance on a **loopback** address starts in **dev mode**: no API key, and an event with no project
lands in a `default` project so you can see something work before configuring anything. Dev mode
serves only requests addressed to `localhost` / `127.0.0.1` (a page in your browser cannot reach it
by DNS rebinding), and a non-loopback bind refuses to start unauthenticated.

**Before you point a real app at it**, set `LIGHTTRACK_AUTH_MODE=enforced` and a
`LIGHTTRACK_ADMIN_KEY`, then mint a per-project key (`POST /v1/projects`, then
`POST /v1/projects/<id>/keys`). Dev mode accepts any bearer token as admin and says so loudly at
startup. From your app, the SDKs below need `LIGHTTRACK_PROJECT` (or a project key, which implies
one) — without either, an event has nothing to attribute to.

**Project ids are yours to choose.** `POST /v1/projects` takes an optional `id`; supply one and it is
used verbatim, omit it and the server mints a UUID. A supplied id must be **1–64 characters, starting
with an ASCII letter or digit, then letters, digits, `-`, `_` or `.`** (it is a URL path segment, a
`?project=` value and an env var, so the alphabet is the part that is unambiguous everywhere else) —
anything else is a `400`, and an id already in use is a `409`. It is never silently replaced.

## Your first judged score

The LLM-as-judge is the differentiator, so here is that loop end to end: a project, a **rubric** — the
weighted, anchored contract the judge grades against — and a score. `lt-runner` invokes the judge, so
it needs a judge credential: an authenticated `claude` CLI (the default), or `ANTHROPIC_API_KEY` /
`OPENAI_API_KEY` / `GEMINI_API_KEY` with `--model <provider>/<model>`.

```bash
# 1. a project with an id you choose — the same id goes in LIGHTTRACK_PROJECT and in every URL
curl -sX POST localhost:8787/v1/projects -H 'content-type: application/json' \
  -d '{"id":"qa-demo","name":"QA demo"}'

# 2. a rubric: weighted dimensions, anchored levels, and a gating floor on the one that must not slip
cat > rubric.json <<'JSON'
{
  "name": "support-quality",
  "threshold": 0.8,
  "dimensions": [
    { "key": "correctness", "description": "Every factual claim is right and supported by the input.",
      "weight": 3.0, "floor": 0.5,
      "anchors": ["1.0 = fully correct & verifiable", "0.5 = one minor error", "0 = wrong or unsupported"] },
    { "key": "completeness", "description": "Answers every part of the question.", "weight": 2.0 },
    { "key": "concision", "description": "No filler, no restating the question.", "weight": 1.0 }
  ]
}
JSON
lt rubrics create --project qa-demo --file rubric.json
# -> {"id":"f1518732-…","name":"support-quality",…}    that id is what --rubric-id takes

# 3. judge something against it
lt-runner score-text --project qa-demo --rubric-id f1518732-… \
  --input "What is the capital of France, and what river runs through it?" \
  --output "Paris, on the Seine."
# -> value 1.0, pass true, and a per-dimension `detail`: each dimension's score, weight, floor and
#    the judge's own reasoning — the provenance behind the number, not just the number
```

`--rubric-id` is accepted wherever a judge runs — `lt-runner score` (online, over stored events),
`score-text`, `score-traces`, `calibrate`, and a benchmark's `rubric_id` — alongside the freeform
`--rubric "<criteria>"`, which takes plain criteria text and returns a single score with no
dimensions. Pass exactly one of the two. `lt rubrics list --project <id>` and
`lt rubrics show <rubric-id>` read them back. The methodology behind the fields — dimension kinds
(including deterministic checks that cost no tokens), self-consistency, gating floors, the four bias
controls — is [`docs/BENCHMARK_FRAMEWORK.md`](docs/BENCHMARK_FRAMEWORK.md) §3.

## Install

### Container (published & public)
```bash
docker run -p 127.0.0.1:8787:8787 -v lt-data:/data \
  -e LIGHTTRACK_AUTH_MODE=enforced -e LIGHTTRACK_ADMIN_KEY="$(openssl rand -hex 24)" \
  ghcr.io/xkazm04/lighttrack:v0.0.14
curl localhost:8787/health        # -> ok
```
Inside a container the API binds `0.0.0.0`, so it runs **enforced**: pass the same admin key to `lt`
(`LIGHTTRACK_KEY`) and let `lt init` mint your app a project key. Dev mode is for a loopback bind
(the binaries below) only.
The image bundles **all backends** (SQLite by default; set `LIGHTTRACK_DATABASE_URL` for
Postgres/Firestore) and **all binaries** (`lighttrack-api`, `lt-runner`, `lt-mcp`, `lt`); it is built
for linux/amd64 + linux/arm64. A `:latest` tag is published and currently tracks the newest release —
**pin an explicit version tag** in anything you deploy so a new release can't move under you. Tags
track the [Releases](https://github.com/xkazm04/lighttrack/releases) page.

### Prebuilt binaries
Download a tarball/zip from [Releases](https://github.com/xkazm04/lighttrack/releases), or install the
latest in one line:
```bash
curl -fsSL https://raw.githubusercontent.com/xkazm04/lighttrack/main/deploy/install.sh | sh    # Linux / macOS
```
```powershell
irm https://raw.githubusercontent.com/xkazm04/lighttrack/main/deploy/install.ps1 | iex          # Windows
```

### From source
```powershell
cargo build --release
target/release/lighttrack-api     # binds 127.0.0.1:8787 (override with LIGHTTRACK_BIND)
```

### Guided setup
Run **`/onboard`** in Claude Code from this repo — it walks you through picking a database + deploy
target, collects the credentials your choices need, then deploys and verifies for you.

## Supported tooling to integrate with

### App SDKs — send your LLM calls
Thin, **fire-and-forget** clients: non-blocking, best-effort, and they never throw into your app. They
wrap a provider response, normalize `{provider, model, usage}`, and POST to `/v1/events`; the server
derives the project from the API key and computes cost. Full docs: [`clients/`](clients/README.md).

| Language | Install | Notes |
|---|---|---|
| Python | `pip install ./clients/python` | stdlib only, background daemon thread |
| TypeScript / JS | `npm install` in `clients/typescript` (or vendor it) | zero-dep `fetch`, Node 18+/browser |
| Rust | path/git dep on `lighttrack-client` | reuses `lighttrack-core::LlmEvent` |

```python
from lighttrack import LightTrack
lt = LightTrack(source="my-app")               # env: LIGHTTRACK_URL / _KEY / _PROJECT
resp = openai_client.chat.completions.create(model="gpt-4o", messages=[...])
lt.track_openai(resp, latency_ms=120)          # model + usage → /v1/events; cost priced server-side
```

### LLM providers
| Provider | Used for | Key |
|---|---|---|
| Anthropic (`claude -p`) | judge engine + generation (default) | subscription OAuth or `ANTHROPIC_API_KEY` |
| OpenAI | candidate generation | `OPENAI_API_KEY` |
| Google Gemini | candidate generation | `GEMINI_API_KEY` |
| Codex CLI (`codex exec`) | candidate generation on GPT models, every effort level the model accepts, via a ChatGPT seat — no API spend; isolated from your Codex config, sandboxed read-only, with code execution, shell and web search disabled and each call audited so no answer comes from a tool | ChatGPT login (`codex login`) |
| OpenRouter (gateway) | candidate generation + judging, any lab's model; the only adapter that honours all five effort levels, reports the reasoning-token split, and returns its own $ cost | `OPENROUTER_API_KEY` |

### Billing providers — net revenue against cost
Wire a billing provider to turn cost into **margin**. A signed webhook
(`POST /v1/billing/stripe/webhook?project=<id>`, HMAC-verified — the signature is the auth, so no key
header) streams paid invoices/refunds in as normalized revenue; `lt-runner billing sync` backfills from
the provider API. Then `GET /v1/margin?by=customer|product` returns the revenue − LLM-cost rollup (judge
spend excluded), most-unprofitable first.

| Provider | Ingest | Secrets |
|---|---|---|
| Stripe | webhook (HMAC-SHA256/hex) + `billing sync` (backfill) | `LIGHTTRACK_STRIPE_WEBHOOK_SECRET`, `STRIPE_API_KEY` |
| Polar | webhook (Standard Webhooks / base64) | `LIGHTTRACK_POLAR_WEBHOOK_SECRET` |

Point each provider's webhook at `…/v1/billing/<provider>/webhook?project=<id>`.

### Databases — select with `LIGHTTRACK_DATABASE_URL`
| Backend | Selector | Best for |
|---|---|---|
| SQLite (bundled) | `LIGHTTRACK_DB=./data/lt.db` (default) | local / single VM |
| Postgres | `postgres://…` — Neon, Supabase, RDS, Cloud SQL, Azure DB | cross-cloud default |
| Firestore | `firestore://<project-id>` | GCP-native |

SQLite runs in WAL mode, so the database is three files (`lt.db`, `lt.db-wal`, `lt.db-shm`) — back up
and mount the **directory**, not the single file. Reads come from a connection pool
(`LIGHTTRACK_SQLITE_READ_POOL`, default 4) so dashboard queries don't queue behind ingest.

### Deploy targets
| Target | How |
|---|---|
| Docker Compose | `deploy/compose/` — SQLite, or `docker-compose.postgres.yml` (Postgres + Grafana) |
| Kubernetes | `helm install lighttrack deploy/helm/lighttrack -f values.yaml` |
| GCP / Azure | Terraform modules in `deploy/terraform/modules/{gcp,azure}` (Cloud Run / Container Apps) |
| Bare binary | install script above, or `cargo build --release` |

### Observability & agents
- **Grafana** — provisioned datasource + dashboard JSON in [`dashboards/grafana/`](dashboards/grafana)
  (over the Postgres store; brought up by the Postgres compose file).
- **MCP** — `lt-mcp` exposes rendered read tools + slash-command workflows to Claude Code / any MCP
  client (see below).
- **MCP builder** — plan, render (TypeScript or Python, `lt mcp new`), lint and eval-gate your own MCP
  server (`lt mcp`, `lt-runner try`, the `lighttrack-mcp-builder` skill), then watch its tool calls in
  production: [`docs/MCP_BUILDER.md`](docs/MCP_BUILDER.md).

## Status
**v0.0.14 — early but functional, and published** (latest tag on the
[Releases](https://github.com/xkazm04/lighttrack/releases) page). Implemented: the core data plane
(events / traces / cost / limits / scores), **all three store backends** (SQLite / Postgres /
Firestore), the multi-provider judge + benchmark engine, whole-trace judging on a
budget, failure-mode lists, scheduled online sampling (`lt-runner schedule`), the collective leaderboard, the **three client SDKs**, the MCP server, the
operator CLI, and the deploy assets above (Compose / Helm / Terraform / installers / GHCR image).
Still planned: DuckDB / libSQL / BigQuery backends, AWS Terraform, and applying the Helm/Terraform
assets against real cloud credentials. See [`docs/ROADMAP.md`](docs/ROADMAP.md).

## Layout
```
crates/core             event model, price book + cost calc, limits, scoring types
crates/store            Store trait + SQLite backend (bundled)
crates/store-pg         Postgres backend (sqlx)
crates/store-firestore  Firestore backend (REST, no gRPC)
crates/engine           judge + multi-provider generation (claude / openai / gemini)
crates/anon             dataset anonymization
crates/api              ingest + query REST service (axum)
crates/runner           judge/benchmark + queue worker (drives `claude -p`)
crates/mcp              MCP server (read tools + gated writes)
crates/cli              operator CLI (`lt`)
clients/                Python / TypeScript / Rust app SDKs
deploy/                 Dockerfile, Compose, Helm, Terraform, install scripts
dashboards/grafana/     provisioned datasource + dashboard
config/                 pricing.json, lighttrack.example.toml
schema/                 SQLite (local) + Postgres DDL
docs/                   architecture, data model, packaging, roadmap, decisions
```

## Use from Claude Code (MCP)
`lt-mcp` is an MCP server over the API, covering events and traces, costs and use-cases, margin and
forecast, scores, limits, prices, projects, benchmarks and their CI gate, datasets, rubrics, the prompt
registry, jobs, the relay fleet and the collective leaderboard. Writes are **off by default**, gated
behind `LIGHTTRACK_MCP_ALLOW_WRITES=1` on top of the API's admin checks; key-minting is deliberately not
exposed. For an agent, set `LIGHTTRACK_MCP_ALLOW_WRITES=operate` and give it a key minted with
`lt keys create --scope read --scope operate`: it can start a stored benchmark and read the result,
and it is refused (403 `ground_truth`) on every route that writes labels, scores, baselines or rubrics.

The exact catalog — every tool, the route behind it, and the `lt` verb and renderer beside it — is
generated from the endpoint contract into **[docs/API.md](docs/API.md)**, with the counts at the top.
No number here is maintained by hand: the ones that were said 28 and 15 long after they were 43 and 21.

A project-scoped [`.mcp.json`](.mcp.json) is committed, so after `cargo build` and starting the API on
`:8787`, open Claude Code in this repo and approve the `lighttrack` server — then ask *"what did project
qa-demo spend?"* or *"did the latest capitals-qa run regress?"*.

**Rendered output.** Tool results come back as compact **Markdown** — aligned tables, ✅/❌/⚠️ status
glyphs, and `▁▃▅▇` trend sparklines (cost rollups, benchmark leaderboards, limit status) — alongside the
raw object as `structuredContent` (each read tool also declares an `outputSchema`). The same render layer
powers the `lt` CLI (tables on a TTY; `--json` to opt out) and the `lt-runner bench` compare leaderboard.

**Slash commands.** The server ships MCP prompts that Claude Code surfaces as slash commands:
`/lighttrack:cost-report`, `/lighttrack:limit-check`, `/lighttrack:benchmark-leaderboard`,
`/lighttrack:score-triage`, `/lighttrack:recent-activity`, `/lighttrack:price-book`,
`/lighttrack:margin-report`. Those seven name read tools only.

Three more are operator journeys (track residue), and they are not all read-only:

- `/lighttrack:why-red <benchmark> [run]` reads the gate, the regression diff, the case statistics
  and, for a replay benchmark, the replay, then names the targeted re-run to request
  (`enqueue_benchmark` with `cases`, or `lt-runner bench --benchmark <id> --cases … --gate`). It
  does not start it, and it says that a targeted re-run is never a verdict.
- `/lighttrack:replay-my-change <project> <name> <candidate> <since>` **starts a paid job**: it
  asks the agent to call `start_replay` with a spend ceiling and then poll `get_replay`. The tool
  is listed only under `LIGHTTRACK_MCP_ALLOW_WRITES=operate` (or `=1`); in a read-only session the
  prompt tells the agent to hand you the `lt-runner replay` line instead.
- `/lighttrack:propose-cases <benchmark>` reads the case statistics and asks for `lt-runner spec
  propose`. The agent cannot apply the result: a proposal is a file you review in git, and an
  operate key is refused on every ground-truth route.

A prompt is text. Whether a write can happen is decided by the tool list and the key, not by the
prompt.

- Windows path is `target/debug/lt-mcp.exe`; on Linux/macOS change it to `target/debug/lt-mcp`.
- In `enforced` auth mode, add `"LIGHTTRACK_KEY": "<admin-or-project-key>"` to the server's `env`.
- Equivalent manual registration: `claude mcp add lighttrack -- <abs-path-to>/lt-mcp.exe`.
- With the MCP-builder skill, as one Claude Code plugin: [`docs/MCP_BUILDER.md`](docs/MCP_BUILDER.md#as-a-claude-code-plugin).

## What the traffic already knows (track residue)

Five features that use what a running application has already recorded, instead of a hand-built
dataset:

- **Outcome ledger.** Post what happened to an answer after it was served (accepted, edited,
  escalated); a policy turns outcomes into labels, and the judge is checked against them.
  [`docs/OUTCOMES.md`](docs/OUTCOMES.md)
- **Traffic replay.** Re-ask recorded requests of a candidate model or prompt and compare it with
  what production served, scored by outcomes where they exist and by the judge where they do not.
  [`docs/REPLAY.md`](docs/REPLAY.md)
- **Mined cases.** Case statistics say which cases still tell targets apart; `lt-runner spec
  propose` drafts cases from outcome disagreements and replay losses as a file you review.
  [`docs/BENCHMARK_FRAMEWORK.md`](docs/BENCHMARK_FRAMEWORK.md)
- **The operate key.** A key scope for an agent: it can start a run or a replay under a stated
  spend ceiling and cannot write a label, a calibration, a policy or a baseline.
  [`docs/API.md`](docs/API.md)
- **Harness Bench.** Run a coding harness on your tasks under two versions of its instruction
  files and check each patch in a sandbox; a target is keyed by a digest of its config, so an
  edited `CLAUDE.md` is a new target. [`docs/HARNESS_BENCH.md`](docs/HARNESS_BENCH.md)

## Key facts to remember
- **Claude Code billing changes 2026-06-15:** headless `claude -p` no longer draws on the normal
  subscription — it meters against a separate monthly **Agent SDK credit** (Max 20x = $200/mo, no rollover)
  at API rates. LightTrack's judge runs against that credit. See [`docs/DECISIONS.md`](docs/DECISIONS.md).
- The **judge engine is unbudgeted** by design; **limits apply only to monitored (incoming) traffic**.

## License
Dual-licensed under either [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option — the
same `MIT OR Apache-2.0` the workspace and client SDK manifests declare.
