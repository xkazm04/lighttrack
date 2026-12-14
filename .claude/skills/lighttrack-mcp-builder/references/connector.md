# Connecting any MCP server to LightTrack

LightTrack records each `tools/call` from the OpenTelemetry span the server's MCP SDK already
emits (the OTel MCP semantic conventions, status Development). Nothing LightTrack-specific runs in
the server: it only needs an OTLP/HTTP **JSON** exporter pointed at LightTrack.

| Setting | Value |
|---|---|
| Endpoint | `${LIGHTTRACK_URL}/v1/traces` (JSON only; protobuf is refused) |
| Header | `authorization: Bearer ${LIGHTTRACK_KEY}`, an `ingest`-scope key |
| `service.name` | The server name rows are recorded under (`OTEL_SERVICE_NAME`) |

What LightTrack reads from a span (attribute names are tried newest first):

- it is a tool call when `gen_ai.tool.name` is set and `mcp.method.name` is `tools/call` or
  `gen_ai.operation.name` is `execute_tool`;
- a SERVER (or unset) span kind is the record; a CLIENT span of the same call is answered
  `unmapped` / `mcp_client_span`, so a client and a server both exporting is not double counting;
- `error.type` (the TypeScript SDK writes `tool_error` for an `isError` result) or a JSON-RPC code
  marks an error; `mcp.protocol.version`, `network.transport`, `mcp.session.id` are kept;
- arguments and results only when the server sets `gen_ai.tool.call.arguments` /
  `gen_ai.tool.call.result` (JSON strings). Strip secret keys before setting them; LightTrack
  scrubs again under the project's redaction policy.

TypeScript (`@modelcontextprotocol/server` 2.x): pass `{ openTelemetry: true }` to `McpServer`,
then register a `NodeTracerProvider` with `BatchSpanProcessor(new OTLPTraceExporter({ url, headers
}))` from `@opentelemetry/exporter-trace-otlp-http`. A server rendered by `lt mcp new` has this in
`src/telemetry.ts`; copy it.

Python (`mcp` 2.x): `MCPServer` already wraps every request in a SERVER span (its
OpenTelemetry middleware is on by default), but the stock OTel Python exporters send protobuf, which
LightTrack refuses. Register a `TracerProvider` with `BatchSpanProcessor(JsonSpanExporter(...))`
from `lighttrack.otel_json` (LightTrack's Python client; one stdlib-only file you can vendor). A
server rendered with `--lang py` has this in `src/<pkg>/telemetry.py`, with capture done by a
server middleware; copy both.

Other spans the SDK emits (`initialize`, notifications, `tools/list`) are not tool calls and are
answered `unmapped` / `not_genai`; that is expected. Check the result with
`lt mcp calls --project <p> --since 10m`.
