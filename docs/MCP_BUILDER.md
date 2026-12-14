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
