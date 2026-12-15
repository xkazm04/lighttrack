# The TypeScript template (`lt mcp new --lang ts`)

What `lt mcp new` writes, and which parts are yours to change.

| File | What it is | Edit? |
|---|---|---|
| `src/index.ts` | Wiring only: telemetry, the server, the stdio transport, flush on exit | Rarely |
| `src/server.ts` | `createServer()`: registers every tool in plan order (the `tools/list` order) | When adding a tool |
| `src/config.ts` | Server identity, protocol revision, base URL and its env var, auth schemes by env NAME | When the plan changes |
| `src/tools/<tool>.ts` | One tool: zod `inputSchema` / `outputSchema`, annotations, a pass-through handler | **Yes**: this is where the work is |
| `src/upstream.ts` | The API client: path/query/header/body, auth from env, actionable errors, 30 s timeout | For auth or transport quirks |
| `src/result.ts` | `run()` turns every failure into `isError`; `shaped()` fits the answer to the output schema | Rarely |
| `src/telemetry.ts` | The LightTrack connector and opt-in capture | No |
| `test/tools.test.ts`, `test/samples.ts` | In-memory client tests: order, annotations, `isError`, output schema, paging, credentials | Add cases; keep the rest |
| `scripts/catalog.ts` | `npm run catalog`: `tools/list` → `evals/mcp/tools.json` | No |
| `src/eval/*.ts`, `test/eval.test.ts` | The lane-2 eval harness (`npm run eval`): runs a model with these tools on loopback, never runs a destructive tool | No |
| `src/http/*.ts`, `test/http.test.ts` | Streamable HTTP (`npm run start:http`), an OAuth 2.1 resource server: JWT checks, RFC 9728 metadata, Host/Origin guards, the `MF-SEC-02` refusal | Only `auth.ts`, for an authorization server with opaque tokens |
| `package.json`, `package-lock.json` | Pinned and locked versions | Bump deliberately |

Rules for a tool file:

- **Keep the contract.** The name, title, description, schemas and annotations came from the
  plan and are what the eval suite tests. Change them in `mcp/plan.json` first, re-lint, then here.
- **Errors are results.** Validation, upstream and unexpected failures come back as `isError: true`
  with a message that says what to do next (`run()` already does this). A JSON-RPC error is only
  for an unknown tool or a malformed request, which the SDK handles.
- **`concise` by default.** `shaped()` keeps only the output schema's fields unless the caller
  asked for `response_format: "detailed"`. Add fields to the schema, not ad hoc to the result.
- **Paginate with an opaque cursor.** Return `nextCursor` and accept it back as `cursor`; never
  expose page numbers or offsets the model has to compute.
- **Credentials stay in the environment.** Never take a key as a tool argument, never log one,
  never echo one in an error. `upstream.ts` names the missing variable, not its value.
- **stdout is the protocol.** Diagnostics go to `console.error` only.
- **Remote means OAuth.** Serve over HTTP only with `MCP_AUTH_ISSUER` and `MCP_AUTH_JWKS_URL` set
  (the entry refuses a mutating tool without them). Never forward the caller's token upstream;
  never loosen the audience check to make a token work: register `MCP_RESOURCE_URL` as the
  audience at the authorization server instead.

After any change: `npm run build && npm test`, then `npm run catalog` and
`lt mcp lint evals/mcp/tools.json`, then the eval loop (steps 5 and 6).
