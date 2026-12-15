# The Python template (`lt mcp new --lang py`)

What `lt mcp new` writes for Python (`mcp` SDK, `MCPServer`, stdio, pytest), and which parts are
yours to change. The package is the server name with `-` and `.` as `_` (`petstore-mcp` →
`src/petstore_mcp/`).

| File | What it is | Edit? |
|---|---|---|
| `src/<pkg>/__main__.py` | Wiring only: telemetry, the server, stdio, flush on exit | Rarely |
| `src/<pkg>/server.py` | `create_server()`: every tool in plan order, the two middlewares | When adding a tool |
| `src/<pkg>/config.py` | Server identity, protocol revision, base URL and its env var, auth schemes by env NAME | When the plan changes |
| `src/<pkg>/tools/<tool>.py` | One tool: the plan's schemas as literals, annotations, a pass-through `handle()` | **Yes**: this is where the work is |
| `src/<pkg>/upstream.py` | The API client (urllib on a worker thread): auth from env, actionable errors, 30 s timeout | For auth or transport quirks |
| `src/<pkg>/result.py` | `@guarded` turns every failure into `isError`; `shaped()` fits the answer to the output schema | Rarely |
| `src/<pkg>/validation.py` | `StrictArguments`: checks every call against the published input schema | No |
| `src/<pkg>/tooling.py` | `define()`: a `Tool` that publishes the plan's schemas as written | No |
| `src/<pkg>/telemetry.py`, `otel_json.py` | The LightTrack connector, opt-in capture, the OTLP/JSON exporter | No |
| `tests/test_tools.py`, `tests/samples.py` | In-process client tests: order, annotations, `isError`, output schema, paging, credentials | Add cases; keep the rest |
| `scripts/catalog.py` | `tools/list` → `evals/mcp/tools.json` | No |
| `src/<pkg>/eval/`, `tests/test_eval.py` | The lane-2 eval harness (`python -m <pkg>.eval`): runs a model with these tools on loopback, never runs a destructive tool | No |
| `src/<pkg>/http/`, `tests/test_http.py` | Streamable HTTP (`python -m <pkg>.http`), an OAuth 2.1 resource server: JWT checks, RFC 9728 metadata, Host/Origin guard, the `MF-SEC-02` refusal | Only `auth.py`, for an authorization server with opaque tokens |
| `pyproject.toml` | Exact pins for the direct dependencies | Bump deliberately |

How it differs from the TypeScript template, and why:

- **The plan's schemas are published as written.** `MCPServer` would derive the schemas from the
  handler's signature (pydantic titles, `anyOf` nulls, no `additionalProperties: false`). The
  catalog, the lint and the eval suite were written against the plan's, so `define()` publishes
  those, and the handler's typed keyword arguments only receive the values.
- **Unknown arguments are refused by middleware.** `MCPServer`'s argument models ignore keys they
  do not know, so a misspelled argument would silently take its default. `StrictArguments` runs
  `jsonschema` against the published input schema first and answers a violation with an
  `isError` naming the problem. Do not remove it from `server.py`; the test suite fails if you do.
- **Argument names must be Python identifiers.** Each argument is a keyword parameter, so the
  renderer refuses `pet-id`, `from` or `_x`; rename it in the plan (descriptions and evals follow)
  or use `--lang ts`.
- **No lockfile.** pip has no standard one: the direct dependencies are pinned exactly in
  `pyproject.toml` and transitive versions resolve at install. Freeze a deployment with
  `pip freeze > requirements.lock` from a clean virtualenv.
- **The protocol revision is newer.** Over stdio the Python SDK speaks `2026-07-28`
  (`server/discover`, no `initialize`), so an export carries `server/discover` and `tools/list`
  spans beside the calls; both are answered `unmapped` / `not_genai`, which is expected.

Rules for a tool module are the TypeScript ones (`references/typescript.md`): keep the contract,
errors are results (`@guarded` already does it), `concise` by default, paginate with an opaque
cursor, and credentials stay in the environment.

Run it:

```text
python -m venv .venv               # then activate it (.venv\Scripts\activate on Windows)
pip install -e ".[test]" && pytest && python scripts/catalog.py
lt mcp lint evals/mcp/tools.json
```
