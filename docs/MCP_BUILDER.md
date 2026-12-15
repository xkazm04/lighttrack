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
| `MF-SEC-02` | No mutating tool on a non-stdio transport without inbound authentication (`server.oauth`; upstream credentials in `server.auth` do not count) | error |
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
`anthropic`, `openai` and `openrouter` targets. `anthropic` means the Messages API here, so it needs
`ANTHROPIC_API_KEY`: without one LightTrack reaches Claude through `claude -p`, which takes no tools,
and a run or a try stops before its first case and says so (D71). `spec check` needs no key.

`crates/runner/tests/tool_lane.rs` runs the real `lt-runner bench --spec … --gate` against a
loopback stub that plays the API and an OpenAI-shaped model: a model calling the expected tools
passes, one that picks the wrong tool exits 3. The fixture suite is
`fixtures/mcp/lighttrack.petstore.yml` (12 cases, 3 held out, 2 negative). `anthropic_lane.rs` tries
the same suite on a mock Messages API, with only the target's `provider` and `model` changed.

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
| `MF-EVAL-INTENT` | error | a case puts a `result` constraint on a call to a destructive tool (the harness records that call as an intent and never runs it, so the constraint could never hold) |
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
| `result_perturb` | one constrained `result` value replaced (lane 2 only: a case with `result` constraints) |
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

**The gate acts on it.** When the spec has a `mutants:` block (`lt mcp evals init` writes one) and an
operator is blind, a run that passed is unverified: exit 4, with `spec_blind:` and the operators in
the decision's reason. A regression still exits 3. Delete the block and the check only reports (D70).

**Real answers: `--from-run`.** A synthesised answer holds only what its case names, so it cannot
show what a model adds on its own. After a run, break the answers it passed as well:

```text
lt-runner spec check --spec evals/mcp/lighttrack.yml --from-run <run id>   # repeatable
```

This reads the run's stored answers from the API (`GET /v1/scores?run=`, so not a run made with
`--no-store-answers`) and still calls no model. The run must be one of a benchmark with the spec's
name. Each answer is first re-scored by the spec as it stands now; one that did not pass, no longer
passes, was cut at the storage cap or whose case is gone is left out, and the output counts each
reason. The rest are broken by the same operators into a second table, held to `must_kill` on its
own: an operator is blind when either table misses the bar. Two more things come out of it:

- **`unchecked petstore_find_pets.limit: sent in pet-001, pet-002`**: the model sent an argument no
  constraint looks at, and changing it changes no score. It does not fail the check, because not
  listing an argument may be the author's choice; constrain it if its value matters.
- A case that could not be synthesised (a `regex` with no `example`) stops being an error when a
  real answer passes it.

A run with no usable answer exits 4. The report's `mutation` block gains `from_run{runs[], answers,
duplicates, skipped{reason: n}, by_operator{}, unchecked[{arg, cases}]}`. The gate's own `mutation`
block never includes real answers: whether a gate is blind must not depend on what a model said that
day (D68).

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

## Fixing a production failure: `lt-runner spec admit`

A tool that errors or is never picked in production (`lt mcp calls --status error`, `lt mcp report
--benchmark`) is usually fixed by editing a description, and kept fixed by a case. That case is worth
having only if it catches the failure, so it has to prove it once:

```text
git show <sha of the failing release>:evals/mcp/tools.json > before.json
lt-runner spec admit --spec evals/mcp/lighttrack.yml --case pet-031 --before before.json
```

Write the case with the request the user made, the call that would have been right, and `"fixes":
"<tool call id>"` (or a few words). `admit` asks every target with a `tools_file` that request
`--samples` times (default 3) with the pre-fix catalog and as many with the spec's current one,
scores the answers with the spec's rubric, and prints one JSON verdict:

| Verdict, per target | Means | Next |
|---|---|---|
| `admitted` | every pre-fix answer failed, every post-fix answer passed | commit the case and the ledger |
| `passes_before` | a pre-fix answer passed | the case does not reproduce the failure: use the real request |
| `fails_after` | a post-fix answer failed | keep editing the description |
| `errored` | a call failed, so a side was not measured | fix the call and run it again |

The case is admitted (exit **0**) when at least one target admits it and none says `fails_after` or
`errored`; otherwise exit **4**. A model that never had the problem does not block it. The command
calls the targets, so their provider keys must be set; it never writes to the API.

**The lock.** `lt-runner spec check` exits 4 while a case with `fixes` has no admission on record for
the case and rubric *as they read now*; the latest one decides. So commit the ledger with the case.
Editing the case or the rubric needs a new admission; editing a description later does not, because
the gate runs the case from then on. A `fixes` case needs an `id` and cannot be `holdout: true`: the
fix was written against it. Two limits: only a target given a catalog can be run on another one, so a
bug in a tool's handler (lane 2, an `http` target) has no pre-fix side to run here; and a case that
passes half the time whatever the catalog is still admitted by luck about 1.6% of the time at 3
samples (raise `--samples` for a request the model finds hard). D69.

## Lane 2: results are right

Lane 1 proves the model picked the right tool with the right arguments. Lane 2 runs the calls and
proves the answer the user gets is right. It needs something lane 1 does not: a place where the tools
actually execute. That place is the rendered server's **eval harness**, a loopback HTTP target:

```text
npm run build && npm run eval          # TypeScript; python -m <module>.eval for Python
lt mcp evals init --catalog evals/mcp/tools.json --out evals/mcp --results   # adds results.yml
lt-runner spec check --spec evals/mcp/results.yml
lt-runner bench --spec evals/mcp/results.yml --gate
```

For each case the harness offers the server's tools to a model (`MCP_EVAL_MODEL` on any
OpenAI-compatible endpoint, `MCP_EVAL_BASE_URL`, key `MCP_EVAL_API_KEY` or `OPENAI_API_KEY`), runs
the loop for at most `MCP_EVAL_MAX_STEPS` turns (default 8) through an in-process MCP client, and
answers LightTrack's HTTP target contract with the transcript as `output`:

```json
{"tool_calls":[{"name":"petstore_get_pet","arguments":{"petId":7},"result":{"id":7,"name":"Rex"}}],
 "answer":"Pet 7 is Rex."}
```

**What runs (D61).** A tool's annotations decide: read-only (`readOnlyHint: true`) executes;
a non-destructive write (`destructiveHint: false`) executes only with `MCP_EVAL_SANDBOX=1`, the
operator's statement that the upstream is a sandbox; anything else, including a tool that states no
annotations (MCP's defaults are destructive), is **never run**. The call is recorded with
`intent: true` and the model is told it was recorded, not executed, so a case can still prove the
model *meant* to delete the right pet. A call the server refused is recorded with `is_error: true`.

**The harness (D63)** binds `127.0.0.1:8788` (`MCP_EVAL_HOST`, `MCP_EVAL_PORT`), accepts only
`POST /eval` (1 MiB body), checks `X-LightTrack-Signature` when `LIGHTTRACK_HTTP_TARGET_SECRET` is
set, refuses a non-loopback host without that secret, **ignores the case's `expected`** (the
reference never reaches the model), uses the spec's `system_prompt` when one is sent, and starts no
telemetry: an eval run is not production traffic.

A lane-2 expectation adds two fields to lane 1's:

```json
{"calls":[{"name":"petstore_get_pet","args":{"petId":{"eq":7}},"result":{"/name":{"eq":"Rex"}}}],
 "answer":"Pet 7 is Rex."}
```

- **`result`** (per call) maps a JSON Pointer into the call's result (`structuredContent`, else its
  text parsed as JSON) to an ordinary argument constraint. The `tool_call` part **`result`** is the
  fraction of those constraints the matched calls' results satisfy; 0 when `name` failed, and no
  credit for a call that was an intent, returned an error, or has no result (the target did not
  execute it). It stays mechanical: a regression on it exits 3.
- **`answer`** is the reference reply. The `answer_correct` dimension is an ordinary `llm`
  dimension, but on a rubric with a `tool_call` dimension **the judge reads the reference `answer`
  and the reply, never the transcript or the expectation document (D62)**: a judge shown the result
  JSON grades the model's arithmetic on it, not what the user was told. A reply that is not a
  transcript reaches the judge unchanged. Until that judge is calibrated on the rubric, a regression
  on `answer_correct` exits **4** (unverified), not 3.

`lt mcp evals init --results` writes `results.yml` beside `lighttrack.yml`: the same `cases.jsonl`,
the harness as an `http:` target, the four `tool_call` parts (`name` and `result` floored at 1) and
`answer_correct`, threshold 0.9. Lane 1 ignores `result` and `answer`, so one case file serves both.
`spec check` synthesises a known-good result from the constraints and adds `result_perturb`
mutants; `evals check` adds `MF-EVAL-INTENT`. `crates/runner/tests/results_lane.rs` runs the real
`bench --gate` against a stub harness and judge: right results pass and the judge's prompts carry
answers, never `tool_calls`; a wrong result regresses and, with an uncalibrated judge, exits 4.

## Rendering a server: `lt mcp new`

`lt mcp new --plan mcp/plan.json --lang ts --out <dir> [--force]` renders a curated plan as a
TypeScript project; `--lang py` renders it as a Python one ([below](#the-python-template)). It
refuses a plan with lint errors, refuses one the template cannot express (a binding to an argument
the schema lacks, an unknown security scheme, a server name npm or Python would reject), and never
overwrites a file without `--force`.

| File | Rendered or copied | What it is |
|---|---|---|
| `src/config.ts` | rendered | identity, protocol revision, base URL and its env var (`<PREFIX>_BASE_URL`), auth schemes by env NAME |
| `src/server.ts` | rendered | `createServer()`: `McpServer` with `openTelemetry: true`, tools registered in plan order |
| `src/tools/<tool>.ts` | rendered | zod v4 schemas from the plan's JSON Schema, all four annotations, a pass-through handler |
| `test/samples.ts` | rendered | per tool: a valid call, a valid upstream answer, an invalid call, the credentials it needs, its paging |
| `package.json`, `package-lock.json`, `README.md`, `.env.example` | substituted | versions from `VERSIONS.toml`; the lockfile pins every transitive package with its hash |
| `src/index.ts`, `src/upstream.ts`, `src/result.ts`, `src/telemetry.ts`, `test/tools.test.ts`, `scripts/catalog.ts`, `tsconfig.json`, `.gitignore`, `evals/mcp/README.md` | copied | wiring, the API client, result shaping, the connector, the test suite, the catalog export |
| `src/eval/{policy,model,harness,http,serve}.ts`, `test/eval.test.ts` | copied | the lane-2 eval harness (`npm run eval`) and its tests |
| `src/http/{config,auth,app,serve}.ts`, `test/http.test.ts` | copied | the Streamable HTTP entry (`npm run start:http`), an OAuth resource server, and its tests |

What the rendered server does by construction:

- **Schemas round-trip.** Every zod node ends in `.meta({...})` with the plan's description, and an
  integer the plan left unbounded gets `minimum: undefined` there: `z.int()` alone would list zod's
  safe-integer range (±9007199254740991) to every model as if the API had said so.
- **Errors are results.** Invalid input, an upstream failure, a missing credential and an
  unexpected throw all come back as `isError: true` with a message that says what to do next (the
  SDK validates input and output; `run()` wraps the handler). Credentials are named, never echoed.
- **`concise` unless asked.** With `response_format`, `concise` keeps only the output schema's
  fields; `detailed` keeps everything that passes it. Cursor paging returns `nextCursor`.
- **stdout is the protocol.** Diagnostics go to stderr; spans flush when stdin closes.

`npm test` runs vitest through an in-memory client: `tools/list` answers in plan order every time,
every tool states all four annotations, invalid input is `isError` (not a protocol error),
`structuredContent` satisfies the output schema, an upstream 500 is an actionable `isError`, a
missing credential is named without its value, and a cursor round-trips. `npm run catalog` writes
`evals/mcp/tools.json` (`lighttrack-tool-catalog/1`) from the live `tools/list`.

The `test-mcp-templates` CI lane (`LIGHTTRACK_TEST_MCP_TEMPLATES=1 cargo test -p lighttrack-mcpgen
--test template_build`, blocking) renders the petstore plan and runs `npm ci`, the build, the tests
and the catalog export, then holds the catalog to the MF-* lint with zero errors. Without the
variable the test announces a skip, so `cargo test --workspace` stays offline. Goldens for the
rendered files are in `crates/mcpgen/tests/golden/ts-petstore/` (`UPDATE_GOLDEN=1` rewrites them).

Bumping a pin: edit `VERSIONS.toml` (version, `read_on`), render, `npm install` in the rendered
project, copy its `package-lock.json` back over `templates/typescript/package-lock.json.tmpl` with
the project's name and version replaced by `{{name}}` / `{{version}}`, and run the lane.
`versions_pinned.rs` fails if `package.json`, the lockfile's root or its resolved tree disagree
with `VERSIONS.toml`.

### The Python template

`--lang py` writes a package named after the server (`petstore-mcp` → `src/petstore_mcp/`) on the
`mcp` SDK's `MCPServer` over stdio, with the same contract as the TypeScript project: tools in plan
order with all four annotations, every failure an actionable `isError`, `concise` unless asked,
cursor paging, credentials by env name only, and the LightTrack connector.

| File | Rendered or copied | What it is |
|---|---|---|
| `src/<pkg>/config.py`, `src/<pkg>/server.py` | rendered | identity and auth by env NAME; `create_server()` with the tools in plan order and two middlewares |
| `src/<pkg>/tools/<tool>.py` | rendered | the plan's JSON Schemas as Python literals, annotations, a typed keyword-only `handle()` |
| `tests/samples.py` | rendered | the same per-tool samples as `test/samples.ts` |
| `pyproject.toml`, `README.md`, `.env.example`, `tests/test_tools.py`, `scripts/catalog.py` | substituted | exact pins from `VERSIONS.toml`; the package name |
| `src/<pkg>/otel_json.py` | copied from `clients/python/lighttrack/otel_json.py` | the OTLP/JSON exporter (the client is not on PyPI) |
| `__main__.py`, `upstream.py`, `result.py`, `validation.py`, `tooling.py`, `telemetry.py`, `.gitignore`, `evals/mcp/README.md` | copied | wiring, the API client, result shaping, argument checking, tool definition, the connector |
| `src/<pkg>/eval/{policy,model,harness,endpoint,__main__}.py`, `tests/test_eval.py` | copied · substituted | the lane-2 eval harness (`python -m <pkg>.eval`) and its tests |
| `src/<pkg>/http/{config,auth,app,__main__}.py`, `tests/test_http.py` | copied · substituted | the Streamable HTTP entry (`python -m <pkg>.http`), an OAuth resource server, and its tests |

Where it has to differ from the TypeScript one:

- **The plan's schemas are published as written.** `MCPServer` derives schemas from a handler's
  signature (pydantic titles, `anyOf` nulls, no `additionalProperties: false`); `define()` builds the
  `Tool` and replaces them with the plan's, so the catalog, the lint and the evals see the same
  schemas the plan was curated with.
- **Strict arguments by middleware.** `MCPServer`'s argument models ignore keys they do not know, so
  a misspelled argument would silently take its default. `StrictArguments` (a server middleware,
  inside the SDK's span) validates every `tools/call` against the published input schema with
  `jsonschema` and answers a violation as `isError`, which the SDK's span then marks `tool_error`.
  The suite's invalid-input case stubs a working upstream and asserts the upstream was never asked,
  so removing the middleware fails 8 tests.
- **Argument names must be Python identifiers** (each is a keyword parameter): the renderer refuses
  `pet-id`, `from` or `_x` with the tool and argument named.
- **Capture is a middleware too** (`telemetry.Capture`), after the argument check: a refused call
  records no arguments.
- **No lockfile.** Direct dependencies are pinned exactly (`mcp`, `opentelemetry-api`/`-sdk`,
  `jsonschema`, `anyio`; `pytest` in the `test` extra; `hatchling` as the build backend), and
  transitive versions resolve at install, since pip has no standard lockfile.

`pip install -e ".[test]" && pytest` runs the suite through the SDK's in-process `Client`;
`python scripts/catalog.py` writes the catalog. The lane renders, installs into a fresh venv, runs
pytest and the export, and lints the catalog, beside the TypeScript project. Goldens are in
`crates/mcpgen/tests/golden/py-petstore/`.

Over stdio the Python SDK negotiates `2026-07-28` (`server/discover`, no `initialize`), so its
export carries `server/discover` and `tools/list` SERVER spans beside the calls (scope
`mcp-python-sdk`); they are answered `unmapped` / `not_genai`. `fixtures/mcp/otlp-tools-call-python.json`
is a recorded export (one successful call with captured arguments and result, one refused for an
unknown argument) and `crates/api/src/otlp/tests_tools_python.rs` holds it to two rows and no event.
The Inspector smoke in the next section works the same with `.venv/Scripts/python.exe -m petstore_mcp` (or
`.venv/bin/python`) as the command; run on 2026-12-14, the row appeared with `error_type:
tool_error`.

### Serving over HTTP: an OAuth 2.1 resource server

Both templates render a second entry point beside stdio: `npm run start:http` (TypeScript) or
`python -m <pkg>.http` (Python) serves the same tools over Streamable HTTP, MCP `2026-07-28`
(stateless: `POST /mcp` only, no sessions), through each SDK's own handler — `createMcpHandler`
behind `@modelcontextprotocol/node`'s `toNodeHandler`, and `MCPServer.streamable_http_app(
stateless_http=True)` under uvicorn — which also answers clients that still send `initialize`.
stdio stays the default (`npm start`, `python -m <pkg>`) and did not change (D66).

| Variable | Default | Meaning |
|---|---|---|
| `MCP_HTTP_HOST`, `MCP_HTTP_PORT` | `127.0.0.1`, `8789` | where it listens (8787 is LightTrack, 8788 the eval harness, 8790 the gateway) |
| `MCP_RESOURCE_URL` | `http://<host>:<port>/mcp` | the endpoint's canonical URL: the tokens' audience, the metadata's `resource`, and the path served |
| `MCP_AUTH_ISSUER`, `MCP_AUTH_JWKS_URL` | unset | the authorization server; both set turns the gate on |
| `MCP_AUTH_SCOPES` | the plan's `server.oauth.scopes` | scopes every token must carry |
| `MCP_ALLOWED_ORIGINS` | none | extra browser origins (hostnames) |

**With an issuer** the server is a resource server and nothing more (D64): it serves RFC 9728
metadata at `/.well-known/oauth-protected-resource/mcp` (`resource`, `authorization_servers`,
`scopes_supported`, `bearer_methods_supported`), and accepts a request only with a bearer JWT whose
signature verifies against the JWKS with an asymmetric algorithm (`none` and HMAC refused), whose
`iss` equals the issuer, whose `aud` names the resource URL (RFC 8707), which has not expired and
which carries the required scopes (`scope`, or `scp`). A missing or bad token is `401` with
`WWW-Authenticate: Bearer error="invalid_token", resource_metadata="…"`; a missing scope is `403
insufficient_scope`; keys that cannot be fetched are a `500`, not the client's fault. The token is
never forwarded: the upstream API is still called with the server's own credential. Issuer, JWKS and
resource URLs must be HTTPS unless loopback. Client registration (CIMD, DCR) happens between the
client and the authorization server; nothing in the resource server takes part.

**Without an issuer** the entry refuses to start when any registered tool is not `readOnlyHint:
true` — the runtime twin of `MF-SEC-02`, which names the rule and the tools — and refuses any
non-loopback bind or resource URL, so an unauthenticated HTTP server is a read-only one on loopback
(D65). Mutating tools are read from the registered tools' annotations at startup, so a tool added by
hand counts. `Host` and `Origin` are checked on every route before anything else (DNS rebinding):
loopback names when bound to loopback, else the resource URL's host, plus `MCP_ALLOWED_ORIGINS`.

`test/http.test.ts` and `tests/test_http.py` (14 tests each) hold all of it, offline: tokens are
signed in the test with a fresh key, the upstream is stubbed, and a real SDK client talks Streamable
HTTP to the app, lists the tools in plan order, calls one, and the test asserts the upstream never saw
the client's token. Both run in the `test-mcp-templates` lane. On 2026-12-15 both entries were also
started on a real port: without an issuer the petstore server exits 1 naming `MF-SEC-02` and its four
mutating tools; with one, the metadata answered 200, an unauthenticated POST 401 with the
`resource_metadata` challenge, and a foreign `Origin` 403.

## Connecting a server to LightTrack

A server reports its tool calls to LightTrack as OpenTelemetry spans on the existing OTLP door
(`POST /v1/traces`, JSON only). Start it with three variables:

```text
LIGHTTRACK_URL=http://localhost:8787
LIGHTTRACK_KEY=<an ingest-scope key: lt keys create --project <project> --scope ingest>
OTEL_SERVICE_NAME=petstore-mcp
```

and every `tools/call` becomes a `tool_calls` row: tool, server, latency, success or error
(`error_type: "tool_error"` when the tool answered `isError`, as both SDKs record it), the trace it belongs to and its real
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
`report --benchmark` takes that benchmark's newest run whose report lists cases and groups its
per-case `tool` facts by the first expected tool, so a tool that passes its eval and fails in
production (or the reverse) is one row, with a **Reading** column that says which. The viewer's
`/ui/tools` page renders the same join in the browser, with a 24h/7d/30d/all window on the
production side (see [VIEWER.md](VIEWER.md#tools-uitools)). Firestore deployments do not record tool
calls (the routes answer 501, and the page says so; see `docs/PARITY.md`).

**Smoke test with the MCP Inspector.** With a local `lt-api`, a project and an ingest key, from a
rendered server's directory after `npm run build`:

```text
npx -y @modelcontextprotocol/inspector@2.19.0 --cli \
  -e LIGHTTRACK_URL=http://localhost:8787 -e LIGHTTRACK_KEY=$LIGHTTRACK_KEY -e OTEL_SERVICE_NAME=petstore-mcp \
  -e PETSTORE_BASE_URL=http://127.0.0.1:9 -e PETSTORE_API_KEY=smoke \
  node dist/src/index.js --method tools/call --tool-name petstore_find_pets --tool-arg status=available
lt mcp report --project <project>        # within seconds: 1 call to petstore_find_pets, 1 error
```

The Inspector passes only the `-e` variables to the server. `PETSTORE_BASE_URL` points at a closed
port, so the call is a real `isError` ("Could not reach the API ...") without a real upstream.
Run on 2026-12-14 against a local `lighttrack-api`: the row appeared with `error_type: tool_error`,
17 ms. The Inspector's `engines` is `node ^22.23.4 || ^24.22.1 || >=26.12.1`; on Node 24.14 npm
warns `EBADENGINE` and it still ran.

Over stdio the TypeScript SDK negotiates protocol `2025-11-25` with `initialize`, so an export also
carries `initialize` and `notifications/initialized` SERVER spans; they are answered `unmapped` /
`not_genai`, which is expected.

**Smoke test (no server needed).** With a local `lt-api` and an ingest key, post the recorded export
and read it back:

```text
curl -s -X POST http://localhost:8787/v1/traces -H "authorization: Bearer $LIGHTTRACK_KEY" \
  -H "content-type: application/json" --data @fixtures/mcp/otlp-tools-call.json
lt mcp report --project <project>        # 1 call to petstore_find_pets, 1 error
```

`fixtures/mcp/otlp-tools-call.json` is a real export, recorded 2026-12-14 from the petstore server
`lt mcp new` renders (capture on, upstream answering 503), and `otlp-tools-call-client.json` is the
instrumented client's export of the same call (a CLIENT span, answered `mcp_client_span`). Pass
`--since` wide enough to include the recording, or omit it (no window reads every stored call). The
reads need a `read`-scope key, not the server's ingest key.

## The skill

`lt mcp skill install [--dir <repo>] [--force]` writes the `lighttrack-mcp-builder` skill into
`<repo>/.claude/skills/lighttrack-mcp-builder/` (`SKILL.md` and `references/`). The files are
compiled into `lt` from this repository's `.claude/skills/lighttrack-mcp-builder/`, so there is no
second copy to drift, and a test fails when a file there is not embedded. Agent Skills format:
`name` equals the directory, the description stays under 1,024 characters, `SKILL.md` under 500
lines. Nothing is overwritten without `--force`.

### As a Claude Code plugin

[`.claude-plugin/marketplace.json`](../.claude-plugin/marketplace.json) makes a checkout of this
repository a plugin marketplace with one plugin: the same skill, plus `lt-mcp` as a read-only MCP
server. In Claude Code, with `lt`, `lt-runner` and `lt-mcp` on `PATH`:

```text
/plugin marketplace add <path to this checkout>
/plugin install lighttrack-mcp-builder@lighttrack
```

It has two options: the LightTrack URL (default `http://127.0.0.1:8787`) and a key. Use a
`read`-scope key, or leave it empty for a server in dev mode; Claude Code stores it as a sensitive
value, not in this repository. Writes stay off: the entry does not set
`LIGHTTRACK_MCP_ALLOW_WRITES`. Install the skill one way or the other, not both, or your agent sees
it twice. Check an edit to the file with `claude plugin validate . --strict`.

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

`{schema, inventory_digest, server{name, title?, version, prefix, transport, base_url?, auth[], oauth?{scopes[]}},
tools[], resources[], prompts[], workflows[], excluded[], findings[]}`. A planned tool carries
`name, title?, description, operation, method, path, input_schema, output_schema?, annotations
{read_only, destructive, idempotent, open_world}, paging, response_format, bindings[], auth[]`.
`excluded[]` rows are `{operation, rule, reason}`. `server.auth` lists the credentials the server
uses toward its API; `server.oauth` says it serves HTTP as an OAuth resource server and which scopes
every token must carry (the HTTP entry's default `MCP_AUTH_SCOPES`).

### `evals/mcp/tools.json` — `lighttrack-tool-catalog/1`

`{schema, server{name, version?}, protocol_version?, captured_at?, tools[{name, title?, description,
input_schema, output_schema?, annotations}]}`. The snake_case form of a `tools/list` answer. A raw
`tools/list` (or a JSON-RPC envelope around one) converts with
`lt mcp lint --catalog raw.json --write evals/mcp/tools.json`.

### `evals/mcp/cases.jsonl` and `lighttrack.yml`

One case per line: `{"id", "input", "expected": {"calls": [{"name", "args": {"<arg>": {<one
operator>, "example"?, "ci"?}}}], "order"?, "extra"?}, "holdout"?: true, "fixes"?: "<tool call id or
what broke>"}`. The spec is an ordinary
`bench --spec` file (see [the tool-call lane](#the-tool-call-lane)).

### `.lighttrack/attempts/<spec-name>.jsonl` — `lighttrack-attempt/1`

One line per target per try: `{schema, family, ordinal, budget, variant, tier, n, per_case{<case
id>: 0|1}, pass_rate, delta?, ci95?, alpha_used, claim, resets, at}`. `variant` is the target label,
`tier` is `dev`, `claim` is `exploratory`, `improved` or `refused`, `at` is fixed-width RFC 3339
(nanoseconds, `Z`), like every stored timestamp.
`per_case` is keyed by case `id` (else `#<position>`), so a try pairs with the previous one even
when cases were reordered.

The same file holds `lighttrack-admission/1` lines, one per target per `spec admit`, whatever the
verdict: `{schema, case, case_digest, fixes?, target, before, after, verdict, at}`, where each side
is `{catalog, samples, passed, errored?, called[]}`, `catalog` is the sha256 of that side's tools and
`case_digest` covers the request, the expectation and the rubric.

Tries are the agent's working state, and only `try` reads them; commit them or not. Admissions are
evidence `spec check` reads, so a suite with a `fixes` case commits the file.

## Pinned versions

`crates/mcpgen/templates/VERSIONS.toml` is the single source. Each row carries the URL it was read
from and the date; a bump is a reviewed diff to that file.

| Item | Pin | Read from (2026-12-14; MCP rows re-read 2026-12-15) |
|---|---|---|
| MCP specification | `2026-07-28` | https://modelcontextprotocol.io/specification/versioning |
| TypeScript SDK | `@modelcontextprotocol/server` 2.5.0, `@modelcontextprotocol/client` 2.5.0 (tests, catalog, eval harness), `@modelcontextprotocol/node` 2.1.2 (the HTTP entry), `zod` 4.6.7 | https://registry.npmjs.org/@modelcontextprotocol/server |
| TypeScript HTTP auth | `jose` 6.3.1 (JWT and JWKS, no dependencies) | https://registry.npmjs.org/jose |
| OpenTelemetry JS | `@opentelemetry/api` 1.9.1, `sdk-trace-node` 2.12.1, `resources` 2.12.1, `exporter-trace-otlp-http` 0.223.2 (the 2.x line: the MCP SDK pins api ~1.9.0, and the 0.30x exporters need ^1.10) | https://registry.npmjs.org/@opentelemetry/sdk-trace-node |
| TypeScript toolchain | `typescript` 7.0.2, `vitest` 5.1.2, `@types/node` 24.19.5 | https://registry.npmjs.org/typescript |
| Python SDK | `mcp` 2.3.0 (`from mcp.server import MCPServer`) | https://pypi.org/pypi/mcp/json |
| Python template | `opentelemetry-api`/`-sdk` 1.46.1, `jsonschema` 4.26.0, `anyio` 4.16.0, `pyjwt[crypto]` 2.15.1, `uvicorn` 0.57.0, `pytest` 9.2.0, `hatchling` 1.33.0 | https://pypi.org/pypi/opentelemetry-sdk/json |
| Inspector | `@modelcontextprotocol/inspector` 2.19.0 | https://registry.npmjs.org/@modelcontextprotocol/inspector |
| OTel MCP semconv | v0.1.0, status Development | https://github.com/open-telemetry/semantic-conventions-genai/blob/main/docs/gen-ai/mcp.md |

## Deferred, with reasons

- **Upgrading `lt-mcp` itself to 2026-07-28.** LightTrack's own MCP server still negotiates
  2025-06-18 (`crates/mcp/src/rpc.rs`) and is stdio-only. Since M9 a rendered server can be served
  remotely behind OAuth while LightTrack's own cannot; a user who registers both in one client sees
  two revisions, which clients handle, but cannot point a remote agent at LightTrack's tools. Not in
  this build (D38); the first follow-up.
- **Gemini tool translation in the engine.** The tool lane runs on `anthropic`, `openai` and
  `openrouter` targets; Gemini models are reachable through OpenRouter.
- **Opaque access tokens in the HTTP entry.** It verifies JWT access tokens against a JWKS (D64); an
  authorization server that only issues opaque tokens needs RFC 7662 introspection, which a team
  adds by replacing the verifier in `src/http/auth.ts` / `http/auth.py`.
- **OTLP protobuf.** LightTrack's OTLP door is JSON only; Python servers export through
  `lighttrack.otel_json.JsonSpanExporter`.
