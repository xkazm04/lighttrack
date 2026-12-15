# M33 — MCP builder: scan, build, judge, connect

Size XL · gate `test-mcp-templates` (new) · track `mcp-forge` (2026-12-14) · contexts: benchmark
runner, scoring engine, OTLP ingest, store, CLI.

The full scope, with every `path:line` it was planned against, is the track's `SCOPE.md`; the
cross-track rules are the host's contract. This brief is the repository's copy of the shape, so the
design survives the track's working files.

## Problem

A team that exposes its API to agents through an MCP server has two unanswered questions: *does an
agent pick the right tool and call it correctly*, and *what happens to those calls in production*.
LightTrack could answer neither. A benchmark target carried no tools (`BenchTarget`), candidates
were generated with no tool list and any `tool_calls` the provider returned were dropped, a case's
`expected` had to be text, and no check compared a call against a per-case expectation. On the
ingest side there was no place for a tool call at all: OTLP refused non-GenAI spans and the events
table is for LLM calls only.

## Design

Four parts. The skill (instructions an agent follows) is separate from the code it calls (CLI verbs,
templates and crates); judgment lives in the skill, everything deterministic lives in code.

1. **Scan and plan.** `lt mcp scan --openapi <file>` (or `--from-lighttrack`) parses OpenAPI 3.0/3.1
   into `mcp/inventory.json` (`lighttrack-mcp-inventory/1`). `lt mcp plan` proposes tools,
   resource templates, prompts and exclusions (`lighttrack-mcp-plan/1`). `lt mcp lint` runs the
   `MF-*` rules over an inventory, a plan or a tool catalog and exits 1 on any error. Code routes
   and SDKs are read by the agent, which writes the same inventory file.
2. **Build.** `lt mcp new --plan … --lang ts|py` renders a small, pinned project (stdio transport)
   from templates embedded in `lighttrack-mcpgen`. Every SDK version comes from
   `crates/mcpgen/templates/VERSIONS.toml`, each row with the URL it was read from and the date.
   Any server, generated or not, enters the eval half through its `tools/list` catalog
   (`lighttrack-tool-catalog/1`).
3. **Judge builder.** A tool-call lane in the benchmark: a target's `tools_file`, an object
   `expected` (`ExpectedCalls`), and a mechanical `tool_call` rubric kind with `name`, `args` and
   `extra` parts. `lt mcp evals init|check` writes and verifies the suite; `lt-runner spec check`
   proves it with synthesised wrong calls (mutants) at zero model calls. The suite is fully
   deterministic, so the gate's trust is `not_applicable` and a regression fails a PR with no
   labels.
4. **Connector.** A `tool_calls` table, written by the OTLP door when a span is an MCP
   `tools/call` or a GenAI `execute_tool`. Tool calls are never `LlmEvent`s: they do not enter
   cost, tokens, limits, usage or rollups. Read through `GET /v1/tool-calls[/stats]`, two MCP read
   tools, `lt mcp calls|report`, and `tool_calls[]` on `GET /v1/traces/{id}`.

The agent's inner loop is `lt-runner try`: dev cases only (never `holdout: true` ones), one line per
attempt in `.lighttrack/attempts/<spec>.jsonl`, and "improved" claimed only at α divided by the
attempt budget.

## Write set

New crate `crates/mcpgen`; core `tool_catalog.rs`, `tool_expect.rs`, `tool_call.rs`; engine
`scorers/tool_call.rs`, `tool_render.rs`; runner `spec/` keys, `try_cmd.rs`, `ledger.rs`,
`mutate/`, `spec_check.rs`; store `tool_calls` surface (SQLite, Postgres; Firestore refuses); API
`otlp/tool_span.rs`, `tool_calls.rs`; contract `endpoints/tool_calls.rs`; CLI `mcp/`; skill
`.claude/skills/lighttrack-mcp-builder/`; Python `clients/python/lighttrack/otel_json.py`.

## Non-goals in this build

Upgrading `lt-mcp` to MCP 2026-07-28; Anthropic and Gemini tool translation in the engine;
streamable HTTP and OAuth in the templates; executing tools during an eval ("results are right");
a viewer Tools page; protobuf OTLP; a sealed exam. Each is listed with its reason in
`docs/MCP_BUILDER.md`.

## Acceptance

Per milestone, in the track's `SCOPE.md` §1.3–§1.7 and §6: golden scans, must-fail lint fixtures,
the tool lane against a mock OpenAI-compatible server (exit 3 without calibration), mutation kills
with zero provider requests, a null simulation for the attempt ledger, OTLP mapping to one
`tool_calls` row and zero events, SQLite and Postgres conformance, and rendered templates that
build and pass their own tests.

---

# M8–M10 (2026-12-15)

The MVP (M0–M7) is merged. These milestones are built in the order below, each designed here before
its code; their decisions are D61 and up in `docs/DECISIONS.md`.

## M8 — lane 2, "results are right"

**Problem.** Lane 1 proves a model *chooses* the right tool with the right arguments. It never runs
the call, so it cannot see a server that answers wrongly, a handler that drops a field, or a model
that calls correctly and then tells the user something the result does not say.

**Design.**

- **The harness.** Both templates gain an eval server: `npm run eval` (TypeScript,
  `src/eval/serve.ts`) or `python -m <module>.eval` (Python). It speaks LightTrack's HTTP-target
  contract (`crates/engine/src/http_target.rs`): `POST /eval` with `{input, expected?,
  system_prompt?}` returns `{output, usage?}`. Per request it connects the server's own tools over an
  in-memory client, offers them to a model through an OpenAI-compatible chat-completions endpoint
  (`MCP_EVAL_BASE_URL`, `MCP_EVAL_API_KEY`, `MCP_EVAL_MODEL`), runs the tool loop for at most
  `MCP_EVAL_MAX_STEPS` model turns, and answers with the transcript as `output`:
  `{"tool_calls":[{"name","arguments","result"?,"is_error"?,"intent"?}],"answer":"…"}`.
  It binds `127.0.0.1` unless told otherwise, verifies `X-LightTrack-Signature` when
  `LIGHTTRACK_HTTP_TARGET_SECRET` is set, **ignores `expected`** (the target contract sends the
  reference; a harness that forwarded it would be graded on the answer key, E3), and never starts
  the telemetry exporter, so eval traffic never becomes production `tool_calls` rows.
- **The destructive-as-intent rule (E4).** What the harness may execute is decided from each tool's
  annotations in `tools/list`, read with MCP's defaults (`readOnlyHint` false, `destructiveHint`
  true when absent): a read-only tool is executed; a destructive tool is **never** executed — the
  call is recorded with `intent: true`, the model is told it was recorded and not run, and the case
  scores it on name and arguments; a non-destructive write (`destructiveHint: false`) is recorded as
  an intent too unless `MCP_EVAL_SANDBOX=1` declares the upstream a sandbox. The rule lives in one
  small module per template with its own tests.
- **`part: result`.** An expected call may carry `result: {"<JSON pointer>": <constraint>}`, the
  same one-operator constraints as `args`, resolved against the call's `result` (its
  `structuredContent`, else its text parsed as JSON). The part scores the fraction of result
  constraints the matched calls satisfy; 0 when `name` failed; a constraint on a call that errored,
  was an intent, or carries no result fails with the reason. A result constraint on a call the
  catalog marks destructive can never be met, so `spec check` reports the case unsynthesizable and
  `lt mcp evals check` refuses it by name (`MF-EVAL-INTENT`).
- **`answer_correct`.** An expectation may carry `answer`, the reference reply. A rubric that has a
  `tool_call` dimension shows its model-judged dimensions a projection, not the raw JSON: the
  expected side is `answer` (absent → reference-free), the output side is the candidate's answer
  text. The projection is applied before the prompt is built, so the judge prompt, the scorer and
  the aggregate are untouched and `judge-eval` replays byte-identically. `lt mcp evals init
  --results` writes `results.yml` beside `lighttrack.yml`: the same cases, an `http:` target at the
  harness, the three lane-1 parts, `tool_result`, and `answer_correct` (`kind: llm`). That one
  dimension is judge-scored, so the gate's trust applies to it: a regression exits 4, not 3, until
  calibration has measured the judge on that rubric (contract §1.11).
- **Mutation.** `known_good` synthesises a result that satisfies each call's result constraints
  (intents carry none), and a `result_perturb` operator changes one constrained result value, so a
  lane-2 spec is mutation-checked like a lane-1 one, still at zero model calls.

**Write set.** core `tool_expect.rs` (result, answer, candidate fields), `tool_answer.rs` (pointer
resolution, judge view); engine `scorers/tool_result.rs`, `judge.rs` + `judge/batch.rs` (projection
only); runner `mutate/` (`result_perturb`); mcpgen templates `src/eval/*` (TS) and `eval/*` (Python)
plus their tests, `evals/` (`--results`, `MF-EVAL-INTENT`); docs.

**Acceptance.** Scorer unit tests for `part: result` (pass, miss, intent, error, absent result,
name failed); judge-view tests (identity without a `tool_call` dimension); `judge-eval` unchanged;
rendered TS and Python harness tests against a stubbed model and upstream: a read call executes and
its result is in the transcript, a destructive call never reaches the upstream, `expected` never
reaches the model, a bad signature is refused; `spec check` kills `result_perturb` on the fixture.

## M9 — streamable HTTP and an OAuth 2.1 resource server in both templates

**Read first (2026-12-15).** The current revision is still `2026-07-28`
(https://modelcontextprotocol.io/specification/versioning). Its Streamable HTTP is stateless: one
MCP endpoint, POST only, no `Mcp-Session-Id`, no GET stream; a server MUST validate `Origin` (403
when present and invalid) and SHOULD bind loopback when local
(https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http). Its
authorization is optional, and when present the server is an OAuth 2.1 *resource server*: it MUST
serve RFC 9728 Protected Resource Metadata with at least one `authorization_servers` entry, MUST
validate that a token was issued for it (RFC 8707 audience), answers 401 for a missing or invalid
token with `WWW-Authenticate: Bearer resource_metadata="…"` and 403 `insufficient_scope` for missing
scopes, and MUST NOT pass a client's token through to anything else
(https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization and
`…/authorization/authorization-server-discovery`). Client registration (CIMD, DCR) is between the
client and the authorization server; a resource server has nothing to implement for it. SDKs
unchanged since M7: `@modelcontextprotocol/server` 2.5.0 ships `createMcpHandler` (stateless, with a
stateless fallback for 2025-era clients), `requireBearerAuth` (with `expectedResource`), the host
and origin guards and `getOAuthProtectedResourceMetadataUrl`; `@modelcontextprotocol/node` 2.1.2
ships `toNodeHandler`. Python `mcp` 2.3.0's `MCPServer(token_verifier=…, auth=AuthSettings(…))`
plus `streamable_http_app(stateless_http=True)` serves the metadata route, the bearer middleware
(`validate_token_resource`) and loopback DNS-rebinding protection. Both were exercised in a scratch
project before this design was written.

**What a rendered project gains.** A second entry point beside stdio (stdio stays the default and is
untouched): `npm run start:http` / `python -m <module>.http`, serving `POST /mcp` on
`127.0.0.1:8789` (`MCP_HTTP_HOST`, `MCP_HTTP_PORT`; 8787 is LightTrack, 8788 the eval harness, 8790
the gateway). With `MCP_AUTH_ISSUER` set it is a resource server:

- **Protected Resource Metadata** at `/.well-known/oauth-protected-resource/mcp` (RFC 9728 §3.1 path
  insertion): `resource` (the canonical URL, `MCP_RESOURCE_URL`, default `http://<host>:<port>/mcp`),
  `authorization_servers: [issuer]`, `scopes_supported` (when any are required),
  `bearer_methods_supported: ["header"]`, `resource_name`.
- **Tokens are JWT access tokens verified locally** against the authorization server's JWKS
  (`MCP_AUTH_JWKS_URL`): signature with an asymmetric algorithm only (RS/PS/ES/EdDSA; `none` and
  HMAC refused), `iss` equal to the issuer, `aud` containing the resource URL, `exp` required.
  Scopes come from `scope` (RFC 9068) or `scp`; required ones from `MCP_AUTH_SCOPES`, defaulting to
  the plan's `server.oauth.scopes`. TypeScript uses `jose` (no dependencies of its own); Python uses
  PyJWT, which `mcp` already depends on, now pinned directly. Opaque tokens (RFC 7662
  introspection) are not supported in this build and the README says so.
- **No passthrough.** The upstream API is still called with the server's own credential from the
  environment; the client's token never leaves the auth gate. A test asserts it.
- **Host and Origin.** Host must be a loopback name when bound to loopback, or the resource URL's
  host; a present `Origin` must be one of those or listed in `MCP_ALLOWED_ORIGINS`; else 403.

**`MF-SEC-02`, enforced twice.** The lint rule read the plan's *upstream* credentials
(`server.auth`) as if they authenticated callers; they authenticate the server to its API, and a
reachable port with a stored API key is the worst case, not a mitigation. It now reads
`server.oauth` (new, optional: `{scopes: [...]}` — "serve as an OAuth resource server"): a mutating
tool on a non-stdio transport without it is an error. The runtime twin is in each template's HTTP
config: the HTTP entry **refuses to start** when any registered tool is not `readOnlyHint: true`
and `MCP_AUTH_ISSUER` is unset (the message names `MF-SEC-02`), and refuses any non-loopback bind
without OAuth even for a read-only server (anyone who can reach the port spends the server's
upstream credential). Mutating tools are read from the registered tools' annotations at startup,
not from a list rendered once, so a tool added by hand counts. Issuer and JWKS URLs must be HTTPS
unless loopback; the resource URL must be HTTPS unless its host is loopback.

**Write set.** mcpgen `plan/mod.rs` (`oauth`), `lint/sec.rs`, `render/{ts,py}` (template lists,
`OAUTH_SCOPES` in config, TS tool modules export `annotations`), templates `src/http/*` (TS),
`http/*` (Python), `test/http.test.ts`, `tests/test_http.py`, package.json / lockfile / pyproject
pins, README and `.env.example`; `VERSIONS.toml` (`jose`, PyJWT, uvicorn; `@modelcontextprotocol/node`
moves from reserved to used); goldens; docs. Nothing in `lt-mcp` (D38).

**Acceptance.** The `test-mcp-templates` lane runs both suites: metadata served and correct; no
token → 401 with `resource_metadata`; wrong audience, wrong issuer, expired, HMAC-signed → 401;
missing scope → 403 `insufficient_scope`; bad Origin or Host → 403; a valid token lists the tools
in plan order and calls one over real Streamable HTTP, and the upstream never sees the client's
token; the HTTP config refuses a mutating server without OAuth (`MF-SEC-02`) and a non-loopback
bind without OAuth. The lint fixture `sec02` still fires, and a plan with upstream credentials but
no `oauth` now fires too.

## M10 — the deferred tail

Each item is its own commit, in BUILD order; one that cannot be done well is cut with the reason.

### M10.1 — `/ui/tools`: each tool's eval beside its production calls (D29's viewer)

`lt mcp report --benchmark` already prints the join (M5). The viewer gets the same screen as a tab
of a benchmark — Overview, Runs, Judge, **Tools** — so the question "does this tool pass its eval
and fail in production, or the reverse?" is one click from the run that answers the first half.

- **One join, in core.** `lighttrack_core::tool_report` takes the project's `ToolCallStats` and the
  benchmark's runs and returns one row per (server, tool) with its production numbers, joined by
  tool name to the latest tool-use run's cases (keyed by first expected tool, as M5 defined), plus a
  row for every tool only the eval names. The CLI and the page both call it. Moving it fixed a bug:
  the CLI picked the "latest" run by a `created_at` field `BenchmarkRun` does not have, so on the
  API's newest-first list it reported the *oldest* run; the latest is now the newest by
  `started_at` (then id) whose report lists cases.
- **A reading per row**, factual, no thresholds: `clean` (eval all pass, no production errors),
  `passes eval, errors in production`, `fails eval, clean in production`, `fails both`, `not called
  in production`, `no eval case`.
- **Window.** Production numbers over `24h`, `7d` (default), `30d` or `all`, a URL parameter like
  every other piece of viewer state.
- **Reads are the API's own.** The page replays `GET /v1/tool-calls/stats` and the runs list with
  the browser's key (D29's rule: never more than `curl` with that key). A backend without tool calls
  (Firestore: 501) renders the eval side and says the backend records none.

**Write set.** core `tool_report.rs`; cli `mcp/calls.rs` (calls core); api `ui/tools.rs`,
`ui/tools_view.rs`, `ui/tests_tools.rs`, `ui/tabs.rs`, `ui/pages.rs`, `ui/mod.rs`,
`ui/params.rs` (`window`), `ui/data.rs` (the stats read). **Acceptance.** Core unit tests (latest
run, eval-only and production-only rows, the reading); the CLI test on the API's real shapes plus a
newest-first regression test; a seeded viewer test that renders the joined table from the newest
run and the tab on the other pages.

### M10.2 — `--from-run`: mutate the answers a real run passed

`spec check` breaks a known-good answer *synthesised* from each case. That answer holds only what the
case names, so the check cannot see what a model adds on its own, and a case whose constraints name no
value (a `regex` without `example`) cannot be checked at all. A finished run has real passing answers.

- **`lt-runner spec check --spec <file> --from-run <run id>`** (repeatable, one per target run) reads
  those answers from the API (`GET /v1/scores?run=`, the stored `detail.candidate`) and breaks each
  one with the same operators, still at zero model calls. The run must belong to a benchmark named
  like the spec; a case is found by its `id` when the run logged one, else by position.
- **An answer earns its place first.** Each is re-scored by the spec *as it stands now*. One that no
  longer passes, was cut at the storage cap, was not stored, or whose case is gone is skipped and
  counted by reason. An answer equal to the synthesised one adds nothing and is counted as such.
- **What is broken.** Only the calls that answer an expected call, and only arguments whose
  constraint holds in that answer: an extra call under `extra: allow`, or an argument already wrong
  in an answer that passed on the threshold, would survive any mutation and report a blindness the
  case never had.
- **Separate tallies.** Real and synthesised mutants are counted apart (`mutation.from_run`), and an
  operator is blind when *either* tally misses `must_kill`, so many easy synthesised kills cannot
  hide a real survivor. The gate's own `mutation` block stays synthesised only: whether a gate is
  blind must not depend on what a model said that day.
- **Unchecked arguments.** An argument the answer sent that the case does not list is perturbed too;
  a survivor is listed under `unchecked` (`petstore_find_pets.limit`, with its cases) and does not
  fail the check — not listing an argument is a choice the author may have made, but now it is a
  visible one.
- **A real passing answer proves a case satisfiable**, so a case that could not be synthesised stops
  being a spec error when one passes it. A run with no usable answer proves nothing: exit 4.

**Write set.** runner `mutate/real.rs` (bases, tallies), `mutate/from_run.rs` (the API reads),
`mutate/{mod,tool_ops,json_ops,report}.rs`, `spec_check.rs`, `cli.rs`. **Acceptance.** Unit tests for
the base rules above; an integration test that gates a run against the stub API, then checks the spec
`--from-run` it with zero model requests.

### M10.3 — the case-admission lock (E5)

When a tool fails in production, the fix is usually a description, and the case added beside it is
what stops the failure coming back. Nothing checks that the case catches the failure: one that
passed all along looks exactly like one that proves the fix.

- **`fixes: "<tool call id, or what broke>"`** is a case key. It marks a regression case and needs an
  `id`. It may not be `holdout: true`: the fix was written against it, so it cannot be held out. It
  is provenance, not measurement, so it is outside the spec digest (like `mined`).
- **`lt-runner spec admit --spec <file> --case <id> --before <pre-fix catalog>`** asks each
  tool-bearing target the case's request `--samples` times (default 3) with the pre-fix catalog and
  as many times with the spec's current one, and scores every answer with the spec's rubric. A target
  **admits** the case when all the pre-fix answers fail and all the post-fix answers pass. All of
  them, because one lucky answer on either side is how a useless case gets in: a case that passes
  half the time whatever the catalog is admitted by chance 1.6% of the time at 3 samples.
- **Verdicts.** `admitted`; `passes_before` (it does not reproduce the failure); `fails_after` (the
  fix does not fix it); `errored` (a call failed, and a failed call is not a failed answer). The case
  is admitted when at least one target admits it and none says `fails_after` or `errored`: a model
  that never had the problem is not a reason to refuse. Two catalogs with the same tools are refused
  before any call.
- **Both sides are recorded**, whatever the verdict: one `lighttrack-admission/1` line per target in
  the attempt ledger, with each side's catalog digest, passes and the tools called, and a digest of
  what was tested (request, expectation, rubric). Every attempt stays on the record, so re-rolling
  until a case gets in is visible as `try`.
- **The lock is in `spec check`**: a `fixes` case whose *latest* admission, for the case and rubric as
  they read now, is not an admitted one makes the check exit 4. Editing the case or the rubric needs a
  new admission; editing descriptions afterwards does not, because from then on the gate runs it.
- `try` skips the new lines (they are not tries) and shares its local scoring with `admit`.

**Write set.** runner `admission.rs` (the record and rules), `admit.rs` (the command),
`local_run.rs` (scoring shared with `try_cmd.rs`), `ledger.rs`, `spec/{keys,case,parse,digest,tools}.rs`,
`spec_check.rs`, `cli.rs`, `main.rs`; the skill's new step 9. **Acceptance.** Rule tests; an
integration test with a mock model that only finds the tool once its description is fixed: the check
exits 4, `admit` refuses a case that already passed, admits the one that failed, and the check then
exits 0 until the case is edited.

### M10.4 — `spec_blind` in `gate::decide`

`spec check` says a suite is blind to a mistake, and exits 4. The gate computes the same block for its
report and then passes the build anyway, so a workflow that runs only the gate reads green from a
suite that would not notice a wrong argument.

- **One more reason in the decision.** `gate::decide_with(status, trust, blind)` is `decide` told which
  operators the spec's own mutation check found blind; `decide(status, trust)` is the same function
  with none, so every outcome it had is unchanged and its tests are untouched.
- **What it changes.** A `passed` run on a blind spec is **unverified** (exit 4), and the reason starts
  with `spec_blind:` and names the operators (then the judge caveat, when there was one). A
  `regressed` run stays exactly what it was: blindness means mistakes can be missed, not that the one
  it caught is not real. A status that is already unverified keeps its own explanation; the report's
  mutation line names the blindness beside it.
- **Who is held to it.** Only a spec with a `mutants:` block, the block that states the bar
  (`must_kill`). A JSON `expected` whose spec checks one field on purpose is blind to the others by
  design, and such gates exist today: without the block nothing about them changes.
- The outcome is computed once per run and shared by the decision and the report, from the
  synthesised answers only (D68).

**Write set.** runner `gate.rs`, `gate_spec_blind_tests.rs`, `bench_cmd.rs`, `report/mcp.rs`,
`spec/tools.rs` (`declared`), `mutate/mod.rs`. **Acceptance.** `decide`'s existing tests unchanged; the
new rule pinned for every status and trust; end to end, the same passing run exits 4 when the spec
declares `mutants:` and its rubric does not check arguments, and 0 when it does not declare it.

### M10.5 — Anthropic tool translation in the engine

The tool lane ran on the OpenAI wire shape only, so a Claude model's tool choice was measured through
OpenRouter: another bill, another router, and not the API the team ships on.

- **One vocabulary, two wires.** The engine's request keeps the OpenAI shape it already carries
  (`tools`, `tool_choice`, assistant `tool_calls`, `tool` turns). `anthropic_tools` translates it to
  the Messages API and the answer back, so the candidate renderer, the scorer, `try`, `spec admit` and
  the gateway change nothing.

  | Engine (OpenAI shape) | Messages API |
  |---|---|
  | `{type: function, function: {name, description, parameters, strict}}` | `{name, description, input_schema, strict}` |
  | `tool_choice` `auto` / `none` / `required` / one function | `{type: auto}` / `none` / `any` / `{type: tool, name}` |
  | assistant `tool_calls`, arguments as JSON text | `tool_use` blocks, `input` an object, after any text |
  | consecutive `tool` turns | one `user` message of `tool_result` blocks, first, then the next user text |
  | `finish_reason` | from `stop_reason`: `tool_use` is `tool_calls`, `refusal` is `content_filter` |

- **What cannot be carried is an error before the request**, as everywhere in `chat.rs`: a tool that is
  not a function, arguments that are not a JSON object, an unknown `tool_choice`, a schema and tools in
  one request (the schema answer *is* a forced tool call), and tool history sent without `tools` (the
  API wants the same list on every turn of the loop).
- **Only with a key.** `claude -p` takes one prompt and no tools. Reading a spec needs no key
  (`refuse_tools_on`, so `spec check` runs in a key-less CI step); running one does (`tools_ready`,
  before the first call, naming `ANTHROPIC_API_KEY`).
- **The gateway's refusal stays whole.** It asks `check_tool_contract(provider, request)` of every
  target in the chain before any seat is spent, so a chain that ends on `claude -p`, `codex` or Gemini
  is still refused, and so is a request one Anthropic target could not carry.
- A model that refuses a forced `tool_choice` answers 400 and that is the caller's answer: retrying
  with `auto` would turn "must call" into "may call".

**Checked against** `platform.claude.com/docs/en/agents-and-tools/tool-use/define-tools` and
`.../handle-tool-calls` on 2026-12-15. No live call is made: the tests answer on a loopback port.

**Write set.** engine `anthropic_tools.rs` and `tool_support.rs` (new), `anthropic_api.rs`, `chat.rs`,
`candidate.rs`, `providers.rs`, `lib.rs`, `tests/anthropic_tools.rs`; gateway `chat.rs`,
`tests_tools.rs`; runner `targets.rs`, `tests/anthropic_lane.rs`. **Acceptance.** The request body a
mock received is the Messages API's shape; parallel calls and a replayed loop round-trip; the petstore
suite passes `try` on a mock Claude with its spec changed only in `provider` and `model`; without a key
it is refused before any request; a judge call's body is unchanged.

### M10.6 — A plugin marketplace entry

`lt mcp skill install` needs `lt` first and wires no MCP server. Claude Code's plugin marketplaces
install both at once from a catalog file in a repository.

- **One file, `.claude-plugin/marketplace.json`.** It lists one plugin, `lighttrack-mcp-builder`: the
  skill, and `lt-mcp` as its MCP server. There is no `plugin.json`: the entry is the manifest.
- **The plugin's root is the skill's own directory** (`source:
  "./.claude/skills/lighttrack-mcp-builder"`), where a root `SKILL.md` loads as the plugin's one
  skill. So the plugin, `lt mcp skill install` and this checkout read the same files. With the
  repository as the source, its development `.mcp.json` (a `target/debug` path) and `CLAUDE.md` would
  sit at the plugin's root too.
- **`lt-mcp` by name, from `PATH`.** A plugin cannot carry a binary for every platform, and the skill
  needs `lt` and `lt-runner` installed anyway. The description says so.
- **Two options, asked at install time:** `lighttrack_url` (default `http://127.0.0.1:8787`) and
  `lighttrack_key` (sensitive, may be empty for a dev-mode server). The key is never in the file.
- **Read-only.** `LIGHTTRACK_MCP_ALLOW_WRITES` is not set and not offered as an option, so the write
  gate stays the deliberate act it is today.
- **No version field:** a plugin without one is versioned by commit, so there is no second number to
  keep in step with the workspace's.

**Nothing is published by this change.** The file does something for others only once it is on the
public remote's default branch, and pushing is the owner's call (D40, D72).

**Checked against** `code.claude.com/docs/en/plugin-marketplaces` and `.../plugins-reference` on
2026-12-15, and with `claude plugin validate . --strict` (Claude Code 2.1.347).

**Write set.** `.claude-plugin/marketplace.json`, `crates/mcp/tests/plugin_entry.rs`, docs.
**Acceptance.** The source directory holds the skill the entry names; `lt-mcp` started exactly as the
entry says, with the options' defaults, lists tools and every one is read-only; every option used is
declared; no key and no write switch in the file.
