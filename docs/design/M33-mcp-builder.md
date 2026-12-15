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
