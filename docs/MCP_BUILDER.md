# MCP builder

Point one skill at an API or a codebase and get two things back:

- a small MCP server on the current protocol revision, with pinned SDK versions;
- a tool-use eval that LightTrack can gate a pull request on without a single human label
  (deterministic checks, proven by mutation).

The server then reports its tool calls to LightTrack, so the eval's history and the production
error rate sit side by side. **The judge and the connector are the point, not the code
generation**: every step after the scan also accepts a server this tool did not generate.

Design brief: [`docs/design/M33-mcp-builder.md`](design/M33-mcp-builder.md).

| Part | Skill (judgment) | Code (deterministic, tested) |
|---|---|---|
| Scan | Reads routes, handlers and SDKs into `mcp/inventory.json` when there is no OpenAPI | `lt mcp scan --openapi <file>` / `--from-lighttrack` |
| Plan | Consolidates, names, writes descriptions, excludes admin and secret operations | `lt mcp plan`, `lt mcp lint` (rules `MF-*`) |
| Build | Handler bodies, the upstream client, error mapping, auth | `lt mcp new --lang ts\|py` (pinned templates) |
| Judge | Writes the user request for each case slot | `lt mcp evals init\|check`, `lt-runner spec check`, `lt-runner try`, `lt-runner bench --spec … --gate` |
| Connect | Wires env and runs one smoke call | `tool_calls` table, `GET /v1/tool-calls[/stats]`, `lt mcp calls\|report` |

Naming: the skill is `lighttrack-mcp-builder`, the crate `lighttrack-mcpgen`, the verbs `lt mcp …`.

## Scan, plan, lint

```text
lt mcp scan --openapi api.yaml            # or a URL; or --from-lighttrack for this deployment
lt mcp plan mcp/inventory.json            # writes mcp/plan.json, prints exclusions and findings
lt mcp lint mcp/plan.json                 # exits 1 on any error
lt mcp lint --catalog raw-tools.json --write evals/mcp/tools.json   # bring your own server
```

Only **OpenAPI 3.0 / 3.1** is parsed by code (JSON or YAML; local `$ref`s only; Swagger 2.0 is
refused by name). For routes in code and client SDKs the agent reads the code and writes the same
inventory file, which `lt mcp lint` then validates.

The plan heuristics turn every operation into one tool unless a rule excludes it:

- **excluded**: deprecated operations, and any mutating operation that mints, rotates or carries
  a credential (`MF-SEC-01`). LightTrack's own `create_key` is excluded this way when it scans itself.
- **names**: `<service prefix>_<snake operationId>`; a bare `id` argument becomes `<resource>_id`.
- **arguments**: path and query parameters plus the fields of an object body, flattened; header and
  cookie parameters are never arguments (credentials travel there, and the server sets them from
  its environment). Every argument is described; `additionalProperties: false`.
- **paging**: a list operation takes an opaque `cursor` and returns `nextCursor`; a `limit`
  default above 50 is clamped to 50. Upstream offset or page paging is encoded into the cursor.
- **annotations**: all four hints are set: `read_only` for GET, `destructive` for DELETE,
  `idempotent` for GET/PUT/DELETE, `open_world: true`.
- **output**: an object `outputSchema` always; an array response is wrapped as `{items}`.
- **resources**: a GET-by-id is also offered as a resource template (`petstore://pets/{petId}`).
- **prompts**: one stub per tag that still has tools.

### Lint rules

| Id | Rule | Severity |
|---|---|---|
| `MF-NAME-01` | Tool name matches `^[A-Za-z0-9_-]+$` and is at most 64 characters. MCP allows `.`; the Claude and OpenAI APIs do not, and OpenAI caps function names at 64 ("Must be a-z, A-Z, 0-9, or contain underscores and dashes, with a maximum length of 64", read 2026-12-14). | error |
| `MF-NAME-02` | Names unique (error); one shared service prefix (warn) | error / warn |
| `MF-DESC-01` | Description present (error) and at least 3 sentences (warn) | error / warn |
| `MF-DESC-02` | Confusable siblings: description token-Jaccard ≥ 0.6. Feeds `evals init` pair slots. | warn |
| `MF-SCHEMA-01` | `inputSchema.type = object`; every argument described; `additionalProperties: false` on a tool with no arguments; no bare `id` | warn |
| `MF-ANNOT-01` | All four hints stated; not both read-only and destructive; consistent with the method (GET ⇒ read-only, DELETE ⇒ destructive) | error |
| `MF-PAGE-01` | List tools take `cursor`, return `nextCursor`, default `limit` ≤ 50 | warn |
| `MF-OUT-01` | An object `outputSchema` is declared | warn |
| `MF-SEC-01` | No secret-minting or credential tool; no credential argument (including one mirrored via `x-mcp-header`) | error |
| `MF-SEC-02` | No mutating tool on a non-stdio transport without authentication | error |
| `MF-CRUD-01` | Five or more tools on one resource: consider consolidating (plan only) | info |

Each rule has a must-fail fixture under `fixtures/mcp/lint/`, and
`crates/mcpgen/tests/lint_rules.rs` asserts every fixture trips exactly its rule while
`clean.catalog.json` trips none.

## The tool-call lane

A tool-use suite is an ordinary `bench --spec` file with three additions, so it gates a pull request
exactly like any other benchmark (`lt-runner bench --spec evals/mcp/lighttrack.yml --gate`):

```yaml
name: petstore-tools
attempts: 20                                   # `lt-runner try` budget (M4)
mutants: { per_case: 4, must_kill: 1.0 }       # `lt-runner spec check` (M3)
rubric:
  threshold: 1.0
  dimensions:
    - { key: tool_name,      kind: tool_call, weight: 2, floor: 1, check: { part: name } }
    - { key: tool_args,      kind: tool_call, weight: 1, check: { part: args } }
    - { key: no_extra_calls, kind: tool_call, weight: 1, check: { part: extra } }
targets:
  - { provider: openai, model: gpt-5.4-mini, system_prompt: "…", tools_file: tools.json }
cases_file: cases.jsonl
```

- **`tools_file`** (target) — a `lighttrack-tool-catalog/1` file. The engine sends it to the model as
  OpenAI `tools` with `tool_choice: "auto"` and grades the calls that come back. It is part of the
  spec digest: changing a tool description is a new definition, so history does not pair across it.
- **Structured `expected`** (case) — an object or array is stored as compact JSON with sorted keys,
  so two spellings of one expectation are one digest. A tool-call expectation is
  `{ "calls": [{ "name": "…", "args": { "<arg>": <constraint> } }], "order": "any"|"exact",
  "extra": "forbid"|"allow" }`; `"calls": []` is a negative case (the right answer calls nothing).
- **Case `id` and `holdout`** — `id` is a non-empty string unique within the spec. `holdout: true`
  marks a case `lt-runner try` never shows the agent (absent means a dev case; there is no
  `holdout: false`).

An argument constraint carries exactly one operator, plus `ci: true` for case-insensitive text:

| Operator | Holds when the argument… |
|---|---|
| `eq` | equals the value (numbers by value: `2 == 2.0`) |
| `in` | equals one of the listed values |
| `regex` | matches the pattern anywhere (unanchored) |
| `range` | is a number, or numeric text, within `{min?, max?}` |
| `contains` | is text containing the substring |
| `present` | is present and not null |
| `any` | anything, including absent (documents an argument without constraining it) |

The `tool_call` kind is mechanical: zero tokens, no judge, so a regression exits 3 whatever any
judge's calibration says. Each `part` is its own dimension, so a rubric weights and floors them
separately. `name` is 1 when every expected call was answered by a call to the same tool (in order,
under `order: exact`); on a negative case, when nothing was called. `args` is the fraction of
constraints the matched calls satisfy, and 0 when `name` failed, so a wrong tool never earns argument
credit. `extra` is 0 when calls beyond the expected ones were made under `extra: forbid`. An
unparseable answer scores 0 on all three with the reason; a malformed constraint is a spec error, not
a score.

**Refused by name, before any call:** `tools_file` on an `http:` target (its endpoint owns its
tools), next to `schema_file`, or on a provider that cannot take caller tools. The lane runs on
`openai` and `openrouter` targets in this build; Claude models are reachable through OpenRouter.

`crates/runner/tests/tool_lane.rs` runs the real `lt-runner bench --spec … --gate` against a
loopback stub that plays the API and an OpenAI-shaped model: a model calling the expected tools
passes, one that picks the wrong tool exits 3. The fixture suite is
`fixtures/mcp/lighttrack.petstore.yml` (12 cases, 3 held out, 2 negative).

**The `tools` report block.** `lt-runner bench --spec … --report` adds a `tools` block to the gate
report whenever a run case carried tool calls, and one **Tools:** line to the PR comment:

```json
"tools": {
  "by_tool":     [{"tool": "petstore_find_pets", "n": 3, "passed": 1, "pass_rate": 0.333}],
  "confusions":  [{"expected": "petstore_find_pets", "chose": "petstore_get_inventory", "n": 3}],
  "arg_misses":  [{"tool": "petstore_find_pets", "arg": "status", "n": 1}],
  "holdout_gap": [{"target": "gpt-5.4-mini", "dev": 0.889, "holdout": 0.667, "gap": 0.222,
                   "n_dev": 9, "n_holdout": 3}]
}
```

`by_tool` keys a case by its first expected tool (`(no call)` for a negative). A confusion pairs an
expected tool that was not called with the tool that was called instead (`(no call)` when nothing
was); `arg_misses` counts constraints a call to the right tool did not meet. `holdout_gap` is dev
pass rate minus held-out pass rate per target, present when a run has both: a large positive gap
says descriptions were tuned to the visible cases. Each run report's per-case rows carry the facts
(`cases[].tool = {expected, called, arg_misses}`); when a run report capped its case list the block
says `cases_truncated: true`.

## Eval suites: init, check, spec check

```text
lt mcp evals init --catalog evals/mcp/tools.json --out evals/mcp   # slots, never overwrites
lt mcp evals check evals/mcp/lighttrack.yml                        # exit 1 on any error
lt-runner spec check --spec evals/mcp/lighttrack.yml               # exit 0 / 4 / 1
```

`evals init` lays out the slots; the skill writes each request. Per tool three slots (`direct`,
`paraphrase`, `indirect`); one `confusable` slot per `MF-DESC-02` pair, expecting the first tool;
one `multi` slot (`order: exact`) per workflow when `--plan` is given; then enough `negative` slots
(`"calls": []`) that at least 10% of the suite expects no call. A seeded draw (`--seed`, default 1)
marks `ceil(n × --holdout)` cases `holdout: true` (default 0.25). Every input, and every required
argument's value, is a `TODO` placeholder. It writes `cases.jsonl`, `lighttrack.yml` (the
deterministic `tool_call` rubric, an `openai/gpt-5.4-mini` target with `tools_file`, `attempts: 20`,
`mutants:`) and a `README.md` with the rules for writing requests.

`evals check` decides whether a suite can be trusted before it runs:

| Rule | Severity | Fires when |
|---|---|---|
| `MF-EVAL-ID` | error | a case has no `id`, or two share one |
| `MF-EVAL-TODO` | error | an input or an expected value still carries the skeleton's `TODO` |
| `MF-EVAL-ARGS` | error · warn | an expectation names a tool or argument the catalog does not declare, a value it names violates the tool's input schema (`type`, `enum`, closed `properties`, `items`), or no known-good call can be built (a `regex` without `example`) · warn: a required argument is not constrained |
| `MF-EVAL-COVER` | error · warn | a catalog tool no case expects (the message names its confusable partner) · fewer than 3 cases for a tool |
| `MF-EVAL-NEG` | error | fewer than `floor(10% × n)` negative cases |
| `MF-EVAL-HOLDOUT` | error | fewer than `floor(share × n)` cases are `holdout: true`, or `holdout` is written as anything but `true` |
| `MF-EVAL-LEAK` | error | 8 consecutive words of a case's input (the whole input when shorter, from 4 words) appear in a tool's title or description; or a case-specific expected value does (named by one case only, not an enum value, and specific: a digit, punctuation, several words, or a capitalised name in the request) |

Schema validity is a structural subset of JSON Schema with no new dependency; a keyword it does not
know is skipped, never guessed. `fixtures/mcp/evals/leak/` must fail with two `MF-EVAL-LEAK` errors.

**`lt-runner spec check`** proves the rubric catches the mistakes it exists for, with **zero model
calls and no API**. For every tool-call or JSON case it synthesises the known-good answer from the
case's constraints (an operator's value, else the constraint's `example`, else a type default for
`present` / `any`), confirms it passes, then breaks it one way at a time and scores each mutant with
the spec's deterministic dimensions (the scorers a run uses). A mutant is **killed** when it scores
below the known-good answer.

| Operator | Mutant |
|---|---|
| `tool_swap` | the right arguments sent to the most similar other tool (word overlap of name, title, description) |
| `arg_drop` | one constrained argument left out |
| `arg_perturb` | one listed argument with another value (out of the set for `in`, past the bound for `range`); arguments declared `{"any": true}` are perturbed too, so a declared lack of constraint is reported |
| `extra_call` | an extra call to the last call's sibling (only under `extra: forbid`) |
| `no_call` | prose, no call |
| `spurious_call` | on a negative case, a call to the tool the request reads most like |
| `json/field_drop` | one leaf of a JSON `expected` removed |
| `json/label_swap` | one scalar leaf replaced by another case's value at the same pointer (else a sentinel) |

`mutants: {operators, per_case, must_kill}` picks the operators (default all), caps mutants per case
per operator (default 4) and sets the kill rate each must reach (default 1.0). Exit **0** when every
operator with mutants reaches `must_kill`; **4** (unverified, the gate's meaning) when one is
**blind**, when the rubric has no deterministic dimension, or when no case could be mutated; **1**
when a case cannot be satisfied as written. `--report <file>` writes `lighttrack-spec-check/1`:
`{schema, spec, spec_digest, exit, mutation}`, where `mutation` is
`{by_operator{op:{n, killed, survivors[{case, mutant}]}}, blind[], unsynthesizable[{case, reason}],
must_kill, text_cases}`. `lt-runner bench --spec … --report` adds the same `mutation` block to the
gate report (and a line to the PR comment) whenever the spec has a case to mutate, recomputed for
free beside the run. Text `expected` cases are not mutated in this build.

## Tuning descriptions: `lt-runner try`

```text
lt-runner try --spec evals/mcp/lighttrack.yml [--target <label>] [--json] [--ledger <file>]
```

The agent's inner loop while it rewrites descriptions. A try runs **only the dev cases** (never a
`holdout: true` case: those are for the gate), generates and scores locally with the spec's rubric
(a deterministic rubric makes no judge call), **never writes to the API**, appends one
`lighttrack-attempt/1` line per target to `.lighttrack/attempts/<spec-name>.jsonl`, and prints one
compact JSON verdict (under 1,600 characters on the fixture):

```json
{"attempt":3,"budget":20,"family":"petstore-tools@b43a8182","resets":0,"tier":"dev","n":9,
 "targets":[{"label":"gpt-5.4-mini","pass":1.0,"was":0.222,"delta":0.7778,"ci95":[0.4897,1.0],
             "verdict":"exploratory_gain"}],
 "alpha_used":0.0025,
 "confusions":[],"arg_misses":[],"failing":[],"cost":{"api_usd":0.000756},
 "next":"holdout not run here; the CI gate runs it"}
```

A dev-only run is kept out of the API on purpose: in the benchmark's history it would become the
"previous comparable run" the CI gate compares against, and the gate runs every case.

**Family.** The spec digest with each target's catalog *content* replaced by its sorted tool names.
Editing a description or a schema is the work the loop exists for and stays one family; editing a
case, the rubric or a target starts a new family, the attempt count restarts at 1, and `resets`
counts every family change the ledger has seen (an agent that keeps rewriting the test to make it
pass shows up there).

**Claim.** Each try is paired, case by case, with the same target's previous try in the family.
`delta` and `ci95` are the paired verdict's (the mean per-case change and its 95% interval, clamped
to [-1, 1]). The *claim* is `improved` only when the gain is significant at `ALPHA / attempts`
(`alpha_used`) and the try is within the budget (`attempts:` in the spec, default 20); otherwise the
target's verdict is `first`, `exploratory_gain`, `exploratory_loss` or `unchanged`, and past the
budget every claim is `refused` (the run is still recorded). The significance test takes the
per-case deltas' variance under the null hypothesis (`Σd / √Σd²`) rather than the plug-in stderr:
on pass/fail outcomes the plug-in stderr shrinks exactly when a try looks best, and simulated null
sessions of 40 tries then claimed `improved` 10-16% of the time on suites of 20 cases or fewer. With
the null variance, `crates/runner/tests/try_ledger.rs` measures at most 1.45% over 2,000 seeds at 6,
12, 20 and 40 cases (≈ 87% for an unadjusted α of 0.05 per try). Report the **best of k** tries to
the user, never the last one as if it were the only one.

`confusions`, `arg_misses` (top 5) and `failing` (case ids, top 12, `failing_more` beyond) are the
agent's next edit. `cost.api_usd` prices a generation the provider did not price from the compiled-in
price book; `cost.unpriced_calls` counts the rest. `errored` counts cases whose call failed (they
are left out of `n` and the pairing). The command exits 0 whatever the verdict: a try informs, the
gate decides.

## Connecting a server to LightTrack

A server reports its tool calls to LightTrack as OpenTelemetry spans on the existing OTLP door
(`POST /v1/traces`, JSON only). Start it with three variables:

```text
LIGHTTRACK_URL=http://localhost:8787
LIGHTTRACK_KEY=<an ingest-scope key: lt keys create --project <project> --scope ingest>
OTEL_SERVICE_NAME=petstore-mcp
```

and every `tools/call` becomes a `tool_calls` row: tool, server, latency, success or error
(`error_type: "tool_error"` when the tool answered `isError`, as the TypeScript SDK records it), the trace it belongs to and its real
parent span. Arguments and results are **not** captured unless the server opts in with
`LIGHTTRACK_MCP_CAPTURE=args,results`; known secret keys are stripped before export, and LightTrack
scrubs again on ingest (the project's persistence policy, the PII scrub and a redaction stamp, as
for an event's payloads). Tool calls are never events: they cost nothing, count against no limit and
appear in no usage or cost number. The mapping is documented in
[OTLP.md](OTLP.md#mcp-tool-spans); the table in [DATA_MODEL.md](DATA_MODEL.md).

Reading them:

```text
lt mcp calls --project petstore --server petstore-mcp --since 1h     # newest first, --cursor pages
lt mcp report --project petstore --since 24h                          # per tool: calls, errors, p50/p95
lt mcp report --project petstore --benchmark <tool-use benchmark id>  # beside each tool's eval pass rate
```

The same reads are `GET /v1/tool-calls` and `GET /v1/tool-calls/stats`, the read-only MCP tools
`list_tool_calls` and `get_tool_call_stats`, and `tool_calls[]` on `GET /v1/traces/{id}`.
`report --benchmark` takes that benchmark's newest run and groups its per-case `tool` facts by the
first expected tool, so a tool that passes its eval and fails in production (or the reverse) is one
row. Firestore deployments do not record tool calls (the routes answer 501; see `docs/PARITY.md`).

**Smoke test (no server needed).** With a local `lt-api` and an ingest key, post the fixture export
and read it back:

```text
curl -s -X POST http://localhost:8787/v1/traces -H "authorization: Bearer $LIGHTTRACK_KEY" \
  -H "content-type: application/json" --data @fixtures/mcp/otlp-tools-call.json
lt mcp report --project <project>        # 1 call to petstore_find_pets, 1 error
```

The fixture's span is dated 2026-12-11; pass `--since` wide enough to include it, or omit it (no
window reads every stored call). The reads need a `read`-scope key, not the server's ingest key.

## The skill

`lt mcp skill install [--dir <repo>] [--force]` writes the `lighttrack-mcp-builder` skill into
`<repo>/.claude/skills/lighttrack-mcp-builder/` (`SKILL.md` and `references/`). The files are
compiled into `lt` from this repository's `.claude/skills/lighttrack-mcp-builder/`, so there is no
second copy to drift, and a test fails when a file there is not embedded. Agent Skills format:
`name` equals the directory, the description stays under 1,024 characters, `SKILL.md` under 500
lines. Nothing is overwritten without `--force`.

The skill's path for a server you already have: capture `tools/list` with the MCP Inspector, lint it
into a catalog, `evals init`, write the requests, `evals check`, `spec check`, then
`bench --spec … --gate` in CI.

## File formats

Every file carries a `schema` field naming its format and version; readers refuse one they do not
know.

### `mcp/inventory.json` — `lighttrack-mcp-inventory/1`

```json
{
  "schema": "lighttrack-mcp-inventory/1",
  "source": { "kind": "openapi", "ref": "api.yaml", "digest": "<sha256 of the source text>" },
  "service": { "name": "petstore", "base_url": "https://petstore.example.com/v1",
               "auth": [{ "id": "api_key", "kind": "api_key", "in": "header", "name": "X-API-Key",
                          "env": "PETSTORE_API_KEY" }] },
  "operations": [{
    "id": "findPets", "method": "GET", "path": "/pets",
    "summary": "…", "description": "…", "tags": ["pets"],
    "params": [{ "name": "status", "in": "query", "required": false, "schema": { "type": "string" } }],
    "body": null, "response": { "type": "array" },
    "auth": ["api_key"], "paging": { "style": "cursor", "param": "cursor", "next": "next_cursor" },
    "mutating": false, "destructive": false, "idempotent": true,
    "source_ref": "#/paths/~1pets/get"
  }]
}
```

The scan stamps the source's digest, not the clock: re-scanning an unchanged document is
byte-identical. Credentials appear only as environment variable *names* (`env`).

### `mcp/plan.json` — `lighttrack-mcp-plan/1`

`{schema, inventory_digest, server{name, title?, version, prefix, transport, base_url?, auth[]},
tools[], resources[], prompts[], workflows[], excluded[], findings[]}`. A planned tool carries
`name, title?, description, operation, method, path, input_schema, output_schema?, annotations
{read_only, destructive, idempotent, open_world}, paging, response_format, bindings[], auth[]`.
`excluded[]` rows are `{operation, rule, reason}`.

### `evals/mcp/tools.json` — `lighttrack-tool-catalog/1`

`{schema, server{name, version?}, protocol_version?, captured_at?, tools[{name, title?, description,
input_schema, output_schema?, annotations}]}`. The snake_case form of a `tools/list` answer. A raw
`tools/list` (or a JSON-RPC envelope around one) converts with
`lt mcp lint --catalog raw.json --write evals/mcp/tools.json`.

### `evals/mcp/cases.jsonl` and `lighttrack.yml`

One case per line: `{"id", "input", "expected": {"calls": [{"name", "args": {"<arg>": {<one
operator>, "example"?, "ci"?}}}], "order"?, "extra"?}, "holdout"?: true}`. The spec is an ordinary
`bench --spec` file (see [the tool-call lane](#the-tool-call-lane)).

### `.lighttrack/attempts/<spec-name>.jsonl` — `lighttrack-attempt/1`

One line per target per try: `{schema, family, ordinal, budget, variant, tier, n, per_case{<case
id>: 0|1}, pass_rate, delta?, ci95?, alpha_used, claim, resets, at}`. `variant` is the target label,
`tier` is `dev`, `claim` is `exploratory`, `improved` or `refused`, `at` is fixed-width RFC 3339
(nanoseconds, `Z`), like every stored timestamp.
`per_case` is keyed by case `id` (else `#<position>`), so a try pairs with the previous one even
when cases were reordered. The file is the agent's working state; commit it or ignore it as you
prefer — nothing reads it but `try`.

## Pinned versions

`crates/mcpgen/templates/VERSIONS.toml` is the single source. Each row carries the URL it was read
from and the date; a bump is a reviewed diff to that file.

| Item | Pin | Read from (2026-12-14) |
|---|---|---|
| MCP specification | `2026-07-28` | https://modelcontextprotocol.io/specification/versioning |
| TypeScript SDK | `@modelcontextprotocol/server` 2.5.0, `@modelcontextprotocol/node` 2.1.2, `zod` 4.6.7 | https://registry.npmjs.org/@modelcontextprotocol/server |
| Python SDK | `mcp` 2.3.0 (`from mcp.server import MCPServer`) | https://pypi.org/pypi/mcp/json |
| Inspector | `@modelcontextprotocol/inspector` 2.19.0 | https://registry.npmjs.org/@modelcontextprotocol/inspector |
| OTel MCP semconv | v0.1.0, status Development | https://github.com/open-telemetry/semantic-conventions-genai/blob/main/docs/gen-ai/mcp.md |

## Deferred, with reasons

- **Upgrading `lt-mcp` itself to 2026-07-28.** LightTrack's own MCP server still negotiates
  2025-06-18 (`crates/mcp/src/rpc.rs`). Not in this build; the first follow-up.
- **Anthropic and Gemini tool translation in the engine.** The tool lane runs on `openai` and
  `openrouter` targets; Claude models are reachable through OpenRouter.
- **Streamable HTTP and OAuth 2.1 in the templates.** The templates are stdio. The official guidance
  prefers remote HTTP for cloud APIs; this build's primary user runs local clients.
- **Executing tools during an eval ("results are right").** Lane 1 scores which tool was called and
  with which arguments.
- **OTLP protobuf.** LightTrack's OTLP door is JSON only; Python servers export through
  `lighttrack.otel_json.JsonSpanExporter`.
