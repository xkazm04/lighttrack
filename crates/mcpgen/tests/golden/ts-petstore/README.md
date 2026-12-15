# petstore-mcp

An MCP server (stdio and Streamable HTTP, MCP spec 2026-07-28) rendered by `lt mcp new` from `mcp/plan.json`.
Every file is yours to edit; the tool files under `src/tools/` are pass-through stubs to the
upstream API, ready to be made smarter.

## Run it

```text
npm ci              # exact versions from package-lock.json
npm run build
npm test            # in-memory client: tools/list, annotations, isError, output schemas, paging
npm start           # stdio; diagnostics go to stderr, stdout is the protocol
npm run start:http  # Streamable HTTP on 127.0.0.1:8789/mcp (see "Serve it over HTTP")
```

Register it with an MCP client as the command `node dist/src/index.js` (absolute path) with the
environment below.

## Environment

| Variable | Purpose |
|---|---|
| `PETSTORE_BASE_URL` | Upstream base URL (default `https://petstore.example.com/v1`) |
| `PETSTORE_API_KEY` | Credential for the `api_key` scheme (api_key) |
| `LIGHTTRACK_URL` | LightTrack API base URL; set it to report every `tools/call` |
| `LIGHTTRACK_KEY` | An ingest-scope LightTrack key (`lt keys create --project <p> --scope ingest`) |
| `OTEL_SERVICE_NAME` | The server name tool calls are recorded under (default `petstore-mcp`) |
| `LIGHTTRACK_MCP_CAPTURE` | `off` (default), `args`, `results` or `args,results` |
| `MCP_EVAL_MODEL`, `MCP_EVAL_BASE_URL`, `MCP_EVAL_API_KEY` | The eval harness's model (`npm run eval`); the key falls back to `OPENAI_API_KEY` |
| `MCP_EVAL_HOST`, `MCP_EVAL_PORT` | Where the harness listens (default `127.0.0.1:8788`) |
| `MCP_EVAL_SANDBOX` | `1` lets the harness run non-destructive writes; destructive tools never run |
| `MCP_EVAL_MAX_STEPS` | Model turns per case (default 8) |
| `MCP_HTTP_HOST`, `MCP_HTTP_PORT` | Where the HTTP entry listens (default `127.0.0.1:8789`) |
| `MCP_RESOURCE_URL` | The MCP endpoint's public URL: the tokens' audience (default `http://<host>:<port>/mcp`) |
| `MCP_AUTH_ISSUER`, `MCP_AUTH_JWKS_URL` | Your OAuth authorization server's issuer and key set; set both to require tokens |
| `MCP_AUTH_SCOPES` | Scopes every token must carry (space- or comma-separated; default none) |
| `MCP_ALLOWED_ORIGINS` | Extra browser origins (hostnames) allowed to call the HTTP entry |

Credentials are read from the environment at call time. They are never logged, never put in an
error message and never appear in a tool description.

## Tools

- `petstore_find_pets`: Find pets in the store by status or tag. `GET /pets`
- `petstore_add_pet`: Add a pet to the store. `POST /pets`
- `petstore_get_pet_by_id`: Get one pet by its id. `GET /pets/{petId}`
- `petstore_update_pet`: Update a pet's name, tag or status. `PUT /pets/{petId}`
- `petstore_delete_pet`: Delete a pet from the store. `DELETE /pets/{petId}`
- `petstore_get_inventory`: Count pets by sale status. `GET /store/inventory`
- `petstore_place_order`: Place an order for a pet. `POST /store/orders`
- `petstore_get_order_by_id`: Get one order by its id. `GET /store/orders/{orderId}`

Not rendered yet (this template writes tools only): 2 resource template(s), 2 prompt(s). They stay in `mcp/plan.json`.

## Serve it over HTTP (an OAuth 2.1 resource server)

`npm run build && npm run start:http` serves the same tools over Streamable HTTP (MCP 2026-07-28, stateless) at
`http://127.0.0.1:8789/mcp`. stdio stays the default; this is a second entry point.

- **With `MCP_AUTH_ISSUER` and `MCP_AUTH_JWKS_URL`**, every request needs a bearer token from that
  authorization server: a JWT signed with an asymmetric key from the JWKS, `iss` equal to the issuer,
  `aud` naming `MCP_RESOURCE_URL`, an `exp`, and the scopes in `MCP_AUTH_SCOPES`. A missing or bad
  token is answered `401` with `WWW-Authenticate: Bearer resource_metadata="…"`, a missing scope
  `403 insufficient_scope`, and clients discover the authorization server from the metadata at
  `/.well-known/oauth-protected-resource/mcp` (RFC 9728). Register `MCP_RESOURCE_URL` as the
  token's audience (the `resource` indicator, RFC 8707) at your authorization server. Opaque tokens
  (introspection) are not supported; replace the verifier in `src/http/auth.ts` if yours issues only those.
- **Without them** it refuses to start unless every tool is read-only (`MF-SEC-02`: anyone who can
  reach the port could call a mutating tool), and it never listens off loopback.
- The client's token is never sent upstream: the API is still called with this server's own
  credential. `Host` and `Origin` are checked on every request (DNS rebinding).

## Prove the tools are chosen correctly

```text
npm run catalog     # evals/mcp/tools.json, the catalog LightTrack's tools read
```

Then follow `evals/mcp/README.md`: `lt mcp evals init`, write the cases, `lt mcp evals check`,
`lt-runner spec check`, and gate pull requests with `lt-runner bench --spec ... --gate`.

## Prove the results are right (lane 2)

`npm run eval` starts an eval harness on `http://127.0.0.1:8788/eval`, a LightTrack HTTP target:
for each case it offers this server's tools to a model (`MCP_EVAL_MODEL` on any OpenAI-compatible
endpoint), runs the tool loop, and answers with what was called, what each call returned, and the
model's reply. Read-only tools run against the upstream. **Destructive tools never run**: the call is
recorded as an intent and scored on its name and arguments. Non-destructive writes are recorded the
same way unless `MCP_EVAL_SANDBOX=1` says the upstream is a sandbox. The harness never reports its
calls to LightTrack, and off loopback it refuses to start without `LIGHTTRACK_HTTP_TARGET_SECRET`.

```text
npm run build && npm run eval                       # needs MCP_EVAL_MODEL and a key
lt mcp evals init --catalog evals/mcp/tools.json --out evals/mcp --results
lt-runner bench --spec evals/mcp/results.yml --gate
```

`npm run eval` uses `@modelcontextprotocol/client`, a dev dependency: `npm ci` installs it, a
production install (`npm ci --omit=dev`) leaves the harness out.

## Smoke test with the MCP Inspector

```text
npm run build
npx -y @modelcontextprotocol/inspector@2.19.0 --cli node dist/src/index.js --method tools/list
npx -y @modelcontextprotocol/inspector@2.19.0 --cli node dist/src/index.js --method tools/call --tool-name petstore_find_pets
```

The Inspector needs Node ^22.23.4, ^24.22.1 or >=26.12.1. With `LIGHTTRACK_URL` and `LIGHTTRACK_KEY` set, the call
shows up within seconds in `lt mcp report --project <p>`.

## Versions

Pinned on 2026-12-14 from LightTrack's `VERSIONS.toml`, and the lockfile pins every transitive
package with its integrity hash: a bump is a reviewed diff, not a floating range. Check for newer
releases with `npm outdated` before you ship.
