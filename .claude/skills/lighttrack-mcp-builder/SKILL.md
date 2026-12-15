---
name: lighttrack-mcp-builder
description: >-
  Build or harden an MCP server and prove that models choose its tools correctly. Scan an API
  (OpenAPI, or routes read from code) into an inventory, plan tools whose names, descriptions and
  annotations pass the MF-* lint, then turn the server's tools/list into a deterministic tool-use
  eval suite, prove the suite's checks are sensitive with `lt-runner spec check` (mutation testing,
  zero model calls), and gate pull requests with `lt-runner bench --spec ... --gate`, which fails a
  regression with no human labels. Works on a server this skill did not generate. Use when the
  user wants to "build an MCP server for <API>", "write evals for my MCP server", "test which tool
  the model picks", or "gate my MCP server in CI".
argument-hint: "<openapi file or URL | path to an existing MCP server>"
---

# MCP builder: a server whose tool choice is measured

You are building (or taking over) an MCP server and the evidence that its tools are chosen
correctly. The deterministic work — scanning, linting, slot layout, holdout draw, mutation
verdicts, the gate — is done by `lt` and `lt-runner`; your judgment goes into names, descriptions,
and the user requests in each test case. Read `docs/MCP_BUILDER.md` in the LightTrack repository
for the file formats and every rule id.

Argument: an OpenAPI document (path or URL), or the path of an existing server. Ask for it when it
is missing, and ask how the server is started (for example `node build/index.js`).

## Guardrails

- **The tools decide, you write.** Never hand-edit a file a verb generated to make its own check
  pass. Change the input (a description, a case's request) and re-run the verb.
- **Never game a red check.** Do not loosen a constraint, delete a case, add or remove a
  `holdout` marker, or lower `threshold` / `must_kill` to turn a check green. Fix the tool's
  description, or tell the user which case you believe is wrong and why, and let them decide.
- **Descriptions never quote the test.** No case input or case-specific value may appear in a tool
  title or description (`MF-EVAL-LEAK`, enforced by `lt mcp evals check`).
- **No secrets in tools or cases.** Credentials travel in the server's environment, never as a
  tool argument (`MF-SEC-01`), and never in `cases.jsonl`, which is committed.
- **Writes to the user's repository** are `mcp/` (scan and plan files), `evals/mcp/` (the
  suite) and, when asked to build one, the directory `lt mcp new --out` renders. Existing server
  code is the user's: propose changes to it and make them only when asked.

## Steps

### 1. Scan (when wrapping an API)

`lt mcp scan --openapi <file-or-url>` writes `mcp/inventory.json` (OpenAPI 3.0/3.1 only). Without
an OpenAPI document, read the routes and handlers yourself and write the same file by hand, in the
shape `references/inventory.md` gives; then `lt mcp lint mcp/inventory.json`.

### 2. Plan

`lt mcp plan mcp/inventory.json` writes `mcp/plan.json`: one proposed tool per operation, with
credential-minting and deprecated operations already excluded. Curate it with
`references/design-rules.md` — consolidate near-duplicates, rename, and rewrite every description
in three or four sentences (what it does, what it returns, when to use it instead of its nearest
neighbour). `lt mcp lint mcp/plan.json` must exit 0.

### 3. Build, or bring your own server

`lt mcp new --plan mcp/plan.json --lang ts --out <dir>` renders a TypeScript server (stdio, plus a
Streamable HTTP entry that is an OAuth 2.1 resource server; zod schemas, one file per tool, vitest,
the LightTrack connector), every package pinned and locked;
`--lang py` renders the Python one (`MCPServer`, the plan's schemas enforced by middleware, pytest,
the same connector), direct dependencies pinned exactly. Either refuses a plan with lint errors and
never overwrites without `--force`. Then:

```text
cd <dir> && npm ci && npm run build && npm test                         # TypeScript
cd <dir> && python -m venv .venv  # activate it, then:
pip install -e ".[test]" && pytest                                       # Python
```

The tool files are pass-through stubs; make them real (pagination quirks, error wording, response
shaping) following `references/typescript.md` or `references/python.md`, keeping the plan's names,
descriptions, schemas and annotations exactly. Before rendering, check the pins are still current
(`npm view <package> version`, or `https://pypi.org/pypi/<package>/json`, against `VERSIONS.toml`)
and tell the user when one is behind; do not bump it yourself. For another language, implement the
plan with that official SDK. An existing server skips 1–3.

When the user needs the server remote, it runs as `npm run start:http` / `python -m <module>.http`
with their authorization server's `MCP_AUTH_ISSUER` and `MCP_AUTH_JWKS_URL` and the public
`MCP_RESOURCE_URL` registered there as the token audience. Without them it refuses to serve a
mutating tool (`MF-SEC-02`); never work around that refusal, and never put a token in a committed
file.

### 4. Capture the catalog

A rendered server has `npm run catalog` (TypeScript) or `python scripts/catalog.py` (Python),
which writes `evals/mcp/tools.json` itself. Any other:

```text
npx -y @modelcontextprotocol/inspector@2.19.0 --cli <server command> --method tools/list > raw-tools.json
lt mcp lint --catalog raw-tools.json --write evals/mcp/tools.json --server <server-name>
```

The Inspector needs Node `^22.23.4 || ^24.22.1 || >=26.12.1`. Fix every `error` in the server,
re-capture, and repeat until the lint exits 0. `evals/mcp/tools.json` is what the model is shown in
every eval, so it must be the live server's answer, never a hand-edited copy.

### 5. Build the eval suite and gate on it

```text
lt mcp evals init --catalog evals/mcp/tools.json --out evals/mcp
```

writes `cases.jsonl` (slots), `lighttrack.yml` (a deterministic `tool_call` rubric) and a README.
Write every `TODO` input as a real user request, and replace every `TODO` value with the value
that request names — rules in `references/evals.md`. Then:

1. `lt mcp evals check evals/mcp/lighttrack.yml` must exit 0 (ids, placeholders, schema validity,
   coverage, negatives, holdout share, leaks).
2. `lt-runner spec check --spec evals/mcp/lighttrack.yml` must exit 0. Exit 4 names a **blind**
   operator and the surviving cases: the suite would pass that mistake. Constrain the argument the
   survivors name (an `eq` or `in` instead of `any` / `present`), or add the missing rubric part.
   Exit 1 is a case that cannot be satisfied as written: fix the case.
3. `lt-runner bench --spec evals/mcp/lighttrack.yml --gate` runs every case, held-out ones
   included, against the targets in `lighttrack.yml` (`provider: anthropic`, `openai` or
   `openrouter`, with that provider's API key: a Claude seat through `claude -p` takes no tools).
   Because the rubric has no judge model, a
   regression exits 3 with no calibration and no labels. Wire it into CI with the GitHub Action in
   `docs/CI_GATE.md`, and commit a baseline (`--write-baseline .lighttrack/baseline.json`).

Report to the user: the pass rate per target, the cases that failed and which tool was chosen
instead, and the spec-check kill table.

**Lane 2, when the user wants the results checked too.** `lt mcp evals init ... --results` adds
`results.yml`, which targets the rendered server's eval harness (`npm run eval`, or
`python -m <module>.eval`, on `127.0.0.1:8788`). Add `result` constraints and a reference `answer`
to cases (`references/evals.md`), run `lt-runner spec check --spec evals/mcp/results.yml`, then the
gate on `results.yml`. Destructive tools never run there; say so when you report. Its
`answer_correct` dimension is judged: until the judge is calibrated, a regression exits 4
(unverified), and you report it as unverified, not as a pass or a fail.

### 6. Improve descriptions

When cases fail, the fix is almost always a description: say what the tool is for, what it is
*not* for, and how it differs from the tool it was confused with. Loop:

1. Read the last verdict's `confusions`, `arg_misses` and `failing`. Pick the top confusion.
2. Change **one** description (or schema) to separate those two tools. Re-capture the catalog
   (step 4) and re-run `lt mcp evals check` (a description that quotes a case is `MF-EVAL-LEAK`).
3. `lt-runner try --spec evals/mcp/lighttrack.yml --json` — dev cases only, a compact verdict,
   one ledger line in `.lighttrack/attempts/`. It never runs a held-out case; do not look for them.
4. Keep the change if the target's verdict is `improved` or `exploratory_gain`; otherwise revert it.
   Stop when the verdict says `refused` (the attempt budget is spent) or `failing` is empty.

Rules: never change a case, the rubric or a constraint to make a try pass — that starts a new
family and shows up as `resets` in the verdict, and the user will see it. `exploratory_gain` is
not proof; only `improved` is a claim, and only within the budget. Then run the gate (step 5.3),
which runs the held-out cases: a large `tools.holdout_gap` means the descriptions fit the visible
cases, not the task.

Report to the user: **best of k** — the best try's pass rate *and* k, the number of tries it took
(`attempt`), the `resets` count, and the gate's held-out pass rate. Never report the best try as
if it were the only one.

### 7. Connect to LightTrack

Start the server with `LIGHTTRACK_URL`, `LIGHTTRACK_KEY` (an `ingest`-scope key from
`lt keys create --project <p> --scope ingest`) and `OTEL_SERVICE_NAME`. A rendered server is
already wired (`src/telemetry.ts`); for another server, follow `references/connector.md`. Each
`tools/call` becomes a row in `tool_calls`. Arguments and results stay uncaptured unless the user
asks for `LIGHTTRACK_MCP_CAPTURE=args,results`; say what that sends before turning it on. Put the
key in the MCP client's server config or a git-ignored `.env`, never in a committed file.

### 8. Smoke it, then hand over

```text
npx -y @modelcontextprotocol/inspector@2.19.0 --cli -e LIGHTTRACK_URL=<url> -e LIGHTTRACK_KEY=<key> \
  node dist/src/index.js --method tools/call --tool-name <a read-only tool> --tool-arg <k>=<v>
lt mcp report --project <p>          # the call appears within seconds: calls, errors, p50/p95
```

Smoke with a read-only tool, never a destructive one. Then tell the user, in this order: what was
built or changed; the gate's verdict and held-out pass rate; the tries you ran (step 6); the
`lt mcp report --benchmark <id>` view that puts each tool's eval pass rate beside its production
errors; and what is still a stub or unverified.

### 9. When a tool fails in production

`lt mcp report --benchmark <id>` reads "passes eval, errors in production", or a user shows you a
request that went to the wrong tool. Fix it so it stays fixed:

1. Find the call: `lt mcp calls --project <p> --status error`. Keep its id. Save the catalog that
   failed: `git show <sha>:evals/mcp/tools.json > before.json`.
2. Add a dev case with the request the user actually made, the call that would have been right, and
   `"fixes": "<tool call id>"`. Never mark it `holdout`.
3. Change the description and re-capture the catalog (step 4).
4. `lt-runner spec admit --spec evals/mcp/lighttrack.yml --case <id> --before before.json`. Exit 0
   admits it. `passes_before` means your case does not reproduce the failure: go back to the real
   request, do not make the case harder until it fails. `fails_after` means the fix is not one yet.
5. Commit the case, the catalog and `.lighttrack/attempts/` together, then run the gate. `spec check`
   exits 4 for a `fixes` case that was never admitted.

If the tool was the right choice and its handler failed, the catalog is not the problem: fix the
handler and add a unit test beside it; this step has nothing to prove.
