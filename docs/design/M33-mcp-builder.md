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
