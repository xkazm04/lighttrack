# petstore-mcp

An MCP server (stdio and Streamable HTTP, MCP spec 2026-07-28) rendered by `lt mcp new` from `mcp/plan.json`,
on the Python SDK's `MCPServer`. Every file is yours to edit; the tool modules under
`src/petstore_mcp/tools/` are pass-through stubs to the upstream API, ready to be made smarter.

## Run it

```text
python -m venv .venv                 # then activate it (.venv\Scripts\activate on Windows)
pip install -e ".[test]"             # exact direct pins from pyproject.toml; Python >= 3.10
pytest                               # in-process client: tools/list, annotations, isError, output schemas, paging
petstore-mcp                             # stdio; diagnostics go to stderr, stdout is the protocol
python -m petstore_mcp.http            # Streamable HTTP on 127.0.0.1:8789/mcp (see "Serve it over HTTP")
```

Register it with an MCP client as the command `petstore-mcp` from the virtualenv (absolute path to
`.venv/bin/petstore-mcp`, or `.venv\Scripts\petstore-mcp.exe` on Windows), or as
`python -m petstore_mcp`, with the environment below.

## Environment

| Variable | Purpose |
|---|---|
| `PETSTORE_BASE_URL` | Upstream base URL (default `https://petstore.example.com/v1`) |
| `PETSTORE_API_KEY` | Credential for the `api_key` scheme (api_key) |
| `LIGHTTRACK_URL` | LightTrack API base URL; set it to report every `tools/call` |
| `LIGHTTRACK_KEY` | An ingest-scope LightTrack key (`lt keys create --project <p> --scope ingest`) |
| `OTEL_SERVICE_NAME` | The server name tool calls are recorded under (default `petstore-mcp`) |
| `LIGHTTRACK_MCP_CAPTURE` | `off` (default), `args`, `results` or `args,results` |
| `MCP_EVAL_MODEL`, `MCP_EVAL_BASE_URL`, `MCP_EVAL_API_KEY` | The eval harness's model (`python -m petstore_mcp.eval`); the key falls back to `OPENAI_API_KEY` |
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

Spans leave through `src/petstore_mcp/otel_json.py`, a copy of LightTrack's stdlib-only OTLP/JSON
exporter: the OpenTelemetry Python exporters send protobuf, which LightTrack does not accept.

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

## How the schemas are enforced

Each tool publishes the plan's own `inputSchema` and `outputSchema`, not the ones `MCPServer` would
derive from the handler's signature. `src/petstore_mcp/validation.py` checks every `tools/call`
against the published input schema before the SDK sees it, so an unknown or misspelled argument is
an `isError` result the model can correct rather than a silently ignored one.

## Serve it over HTTP (an OAuth 2.1 resource server)

`python -m petstore_mcp.http` serves the same tools over Streamable HTTP (MCP 2026-07-28, stateless) at
`http://127.0.0.1:8789/mcp`. stdio stays the default; this is a second entry point.

- **With `MCP_AUTH_ISSUER` and `MCP_AUTH_JWKS_URL`**, every request needs a bearer token from that
  authorization server: a JWT signed with an asymmetric key from the JWKS, `iss` equal to the issuer,
  `aud` naming `MCP_RESOURCE_URL`, an `exp`, and the scopes in `MCP_AUTH_SCOPES`. A missing or bad
  token is answered `401` with `WWW-Authenticate: Bearer resource_metadata="…"`, a missing scope
  `403 insufficient_scope`, and clients discover the authorization server from the metadata at
  `/.well-known/oauth-protected-resource/mcp` (RFC 9728). Register `MCP_RESOURCE_URL` as the
  token's audience (the `resource` indicator, RFC 8707) at your authorization server. Opaque tokens
  (introspection) are not supported; replace the verifier in `src/petstore_mcp/http/auth.py` if yours issues only those.
- **Without them** it refuses to start unless every tool is read-only (`MF-SEC-02`: anyone who can
  reach the port could call a mutating tool), and it never listens off loopback.
- The client's token is never sent upstream: the API is still called with this server's own
  credential. `Host` and `Origin` are checked on every request (DNS rebinding).

## Prove the tools are chosen correctly

```text
python scripts/catalog.py            # evals/mcp/tools.json, the catalog LightTrack's tools read
```

Then follow `evals/mcp/README.md`: `lt mcp evals init`, write the cases, `lt mcp evals check`,
`lt-runner spec check`, and gate pull requests with `lt-runner bench --spec ... --gate`.

## Prove the results are right (lane 2)

`python -m petstore_mcp.eval` starts an eval harness on `http://127.0.0.1:8788/eval`, a LightTrack
HTTP target: for each case it offers this server's tools to a model (`MCP_EVAL_MODEL` on any
OpenAI-compatible endpoint), runs the tool loop, and answers with what was called, what each call
returned, and the model's reply. Read-only tools run against the upstream. **Destructive tools never
run**: the call is recorded as an intent and scored on its name and arguments. Non-destructive
writes are recorded the same way unless `MCP_EVAL_SANDBOX=1` says the upstream is a sandbox. The
harness never reports its calls to LightTrack, and off loopback it refuses to start without
`LIGHTTRACK_HTTP_TARGET_SECRET`.

```text
python -m petstore_mcp.eval                           # needs MCP_EVAL_MODEL and a key
lt mcp evals init --catalog evals/mcp/tools.json --out evals/mcp --results
lt-runner bench --spec evals/mcp/results.yml --gate
```

## Smoke test with the MCP Inspector

```text
npx -y @modelcontextprotocol/inspector@2.19.0 --cli python -m petstore_mcp --method tools/list
npx -y @modelcontextprotocol/inspector@2.19.0 --cli python -m petstore_mcp --method tools/call --tool-name petstore_find_pets
```

Run them with the virtualenv active. The Inspector needs Node ^22.23.4, ^24.22.1 or >=26.12.1. With
`LIGHTTRACK_URL` and `LIGHTTRACK_KEY` set, the call shows up within seconds in
`lt mcp report --project <p>`.

## Versions

Pinned on 2026-12-14 from LightTrack's `VERSIONS.toml`. The direct dependencies are pinned exactly in
`pyproject.toml`; pip has no standard lockfile, so transitive versions resolve at install time. To
freeze a deployment, `pip freeze > requirements.lock` in a clean virtualenv and install from that.
Check for newer releases with `pip list --outdated` before you ship.
