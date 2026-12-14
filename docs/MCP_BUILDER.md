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
  - { provider: openai, model: gpt-5-mini, system_prompt: "…", tools_file: tools.json }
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
