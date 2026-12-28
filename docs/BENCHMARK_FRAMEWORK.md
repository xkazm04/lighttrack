# LightTrack — Universal Benchmark & Evaluation Framework

Design for hardening the benchmark layer into a reusable, opinionated evaluation framework. Goal: give
teams a *solid default methodology* for LLM evaluation (datasets from real traffic, multi-provider
comparison, a rigorous LLM-as-judge with reports + remediation), since most teams have none.

Status: **design** (extends the shipped Phase 3.5 benchmarks). Drives sub-phases 3.6a–3.6e below.

## 0. Concepts (vocabulary)
- **Dataset** — a versioned set of **DatasetItems**
  `{input, expected?, context?, tags, difficulty?, source_event_id?}`.
  Built by hand, imported, or **sampled from real events** (with anonymization).
- **Difficulty** (M27) — the **ordered** rung a case sits at: `easy < medium < hard`. Not a tag: a
  tag can group cases and cannot rank them, so it cannot answer *"this model handles the easy and
  medium variants; only the hard ones need the expensive config"* — which is the routing decision
  this whole layer exists to inform. It also gives the corpus **discrimination**: a rung every
  target passes carries no information, and neither does one every target fails.
  **Absent means UNGRADED, never medium.** Nobody graded the case; imputing a middle rung would file
  the entire pre-M27 corpus into the tier the routing decision reads closest. The tier filter
  therefore excludes ungraded cases from *every* tier rather than folding them into the middle one.
  See DECISIONS D20 for the ordered-enum-over-tag choice and the degrade rule for an unknown value.
- **PromptVariant** — a named system/instruction prompt under test (`v1`, `v2`, …).
- **Target** — a thing that produces an output: `{provider, model, prompt_variant}`. A benchmark compares
  many targets.
- **Run** — one execution of a benchmark over a dataset for one or more targets, producing **CaseResults**.
- **Rubric** — weighted **dimensions**, each with anchored 0–1 levels; the judge's contract.
- **Report** — aggregated scorecard per target/dimension + **recommendations & "healing"** (remediation).

## 1. Datasets from real data, with anonymization  (#1)
Pipeline: `sample → anonymize → review → freeze`.
- **Sampling** from `events`: by project, time window, model, status, tag; strategies = `recent`, `random`,
  `stratified` (balance by model/outcome), `errors-only`. Target N items; dedupe near-identical inputs.
- **Anonymization** (PII scrub) runs on `input`/`output`/`context` before an item is stored in a dataset:
  - **Heuristic pass (always):** regex for emails, phone numbers, credit cards (Luhn), IBANs, IPs, URLs,
    API keys/secrets, national IDs; replace with typed placeholders (`<EMAIL>`, `<PHONE>`…).
  - **LLM pass (optional):** a `claude -p` call that catches names/orgs/locations/free-text PII the regex
    misses, preserving meaning. Costs per item (judge-engine economics, see DECISIONS D9).
  - Each item records `anonymization: {method, placeholders_count}` for auditability. Original text is
    never copied into the dataset; only the scrubbed version.
- **Output:** a frozen, versioned dataset (immutable once `frozen=true`) so runs are comparable over time.

### 1a. Lineage: the four strategies, and what a version means (M24)

Until M24 this section described one product and shipped another. `Dataset.version` was written as
`1` by `create_dataset` and updated by nothing, so "versioned" was a constant — which quietly
hollowed out the two guards that read it: the paired-test refusal in `runner/history.rs` compared
1 with 1, and a run's `dataset_pin` recorded 1 forever. And exactly one of the four sampling
strategies existed, because sampling was a client loop over "the newest N events with an input".

Both are now real, and the reason the strategies moved to the server is the reason they could not be
written as a client loop: a stratified quota and a uniform draw are statements about the **matched
population**, which a caller that has already fetched a page has thrown away.

- `POST /v1/datasets/:id/items/import` mines rows into an **unfrozen** dataset by
  `{from, filter, strategy, n, dedupe}` ([`ImportSpec`], `crates/core/src/dataset_lineage.rs`):
  - `recent` — newest first (the historical behaviour, still the default);
  - `random` — uniform over what the filter matched;
  - `stratified` — a per-`(model, status)` quota, floored at one per group, so a model with three
    calls all week is represented rather than drowned by the common one;
  - `errors` — failures only (`status <> 'success'` from `events`, `pass = false` from `scores`).
  - `from: scores` joins verdicts to events, which is what makes a **failure-mined** regression set
    expressible at all: the `pass = false` lives on `scores` and the text lives on `events`.
  - `dedupe` collapses a case whose *normalised* input (case-folded, whitespace-collapsed, hashed
    **after** the scrub) already appears in the target set — so two calls differing only in the PII
    the scrubber replaced are one case.
  - Mined production text is scrubbed on the way in, by the same `lighttrack_anon` pass
    `lt-runner dataset build` uses. A server-side import that skipped it would be a strictly easier
    way to copy live PII into an eval corpus than the path it replaces.
- `POST /v1/datasets/:id/fork` makes freezing a **checkpoint rather than a dead end**: the next
  version of the same name, items and their M11 labels copied, `frozen` cleared, `parent_id` linked.
  The parent keeps its freeze and its grades, so the run scored against it stays reproducible.
  Importing into a frozen dataset is a `409`, and the answer to it is a fork.
- `GET /v1/projects/:id/datasets/versions?name=…` walks the lineage, newest version first — the read
  that resolves a run's `dataset_version` pin back to the corpus it names.
- A benchmark may declare a `regression_dataset` at creation — a `create_benchmark` field, like
  `schedule_interval_secs`. `lt-runner score` then appends each failing verdict's event to the
  current unfrozen version of that name, deduped and best-effort: mining is a side effect of scoring,
  and a pass that died because a corpus was unreachable would trade the verdict for the sample.
  The value rides inside the benchmark's `target` object under a **reserved key** the service
  writes; a caller that sends `target.regression_dataset` (or `target.schedule_interval_secs`)
  itself is refused with the field to send instead. `target` is otherwise the caller's to fill, and
  a reserved key a caller may write is not reserved: the runner reads it as policy whoever wrote
  it, and the next key this product carves out of `target` would capture whatever callers already
  keep under that name. A third reserved key, `replay`, marks a traffic-replay benchmark; it has no
  field on this request at all, because `POST /v1/replays` is its only writer
  ([REPLAY.md](REPLAY.md)).
- CLI: `lt datasets versions|fork|import`, `lt-runner dataset build --strategy --from --below
  --dedupe` and `lt-runner dataset import|versions|fork`. MCP: `fork_dataset` and
  `import_dataset_items`, both write-gated behind `LIGHTTRACK_MCP_ALLOW_WRITES`.
- Backends: SQLite and Postgres serve `Surface::DatasetLineage`; Firestore refuses it with a
  documented 501 rather than an empty answer (`docs/PARITY.md`).

### 1b. Difficulty tiers on a case (M27)

A case may be graded on the ordered ladder in §0 (`easy < medium < hard`). The grade is a column
(`dataset_items.difficulty`) on **all three** backends — no backend reads it and drops it on write —
and it rides onto `BenchmarkCase`, so a run's stored corpus still says which cases were the hard
ones after the dataset has moved on.

**A tier is validated on write and degraded on read** (D24), and the two are deliberately different.

- **Write — strict.** `POST /v1/datasets/:id/items` and each inline case of
  `POST /v1/projects/:id/benchmarks` refuse a spelling this ladder does not name with a `400` that
  lists the three rungs. The string was typed on purpose seconds ago, so silently storing the case
  as ungraded produces a corpus that *reads* as graded and is not — which is exactly what happened
  on 2026-09-07, when a live benchmark graded 8 of 18 cases `expert`, was accepted with a `200`, and
  reported a per-tier breakdown over a corpus whose grading had been discarded. One bad rung refuses
  the **whole** request: half a graded benchmark is the failure, not the fix. `easy`/`HARD`/`" hard "`
  all normalise to one stored spelling; `null` and an absent key are both UNGRADED and both fine;
  an empty string, a number and an object are refused.
- **Read — tolerant.** A row already in storage whose tier this build does not recognise degrades to
  UNGRADED and keeps the case (`core::dataset::de_difficulty`). A corpus exported from a system with
  a four-rung ladder imports rather than fails, and a case nobody can read back is a case that has
  left the corpus. Making this half strict would be a regression; a test pins both halves together.
- `POST /v1/datasets/:id/items` takes `difficulty`; omitting it leaves the case UNGRADED, and
  nothing later fills it in.
- `GET /v1/datasets/:id/items?difficulty=hard` narrows a listing to one rung. An unknown spelling is
  a `400`, never a silent full listing — an operator who asked for `hard` and got a mixed corpus
  would read it as the hard tier and conclude the cheap model handles the hard cases. Ungraded cases
  are in no tier and appear under none.
- Mined and promoted cases arrive **ungraded**: an import saw traffic, and a promoted label said the
  output was good, not how hard the case was. Neither is a grade.
- CLI: `lt datasets items <id> [--difficulty hard]` and `lt datasets add <id> --input … [--difficulty
  hard]`. MCP: the tier is an argument of `add_dataset_item` and `list_dataset_items`.

**Per-tier reporting is done** (§2c): compare stratifies each target's report by tier and prints
the cross-target `tier_discrimination` verdict. This milestone is the axis it reads: the tier exists,
persists, round-trips and is queryable.

## 2. Multi-provider / multi-prompt comparison  (#2)
A benchmark defines a **matrix** of targets = `{providers × models} × {prompt variants}`. For each
DatasetItem × target, the framework **generates** an output, then **judges** it.

- **Provider abstraction** (`Generator` trait): `anthropic` (via `claude -p` or API), `openai`,
  `google`, and `openrouter` — a **gateway**, matched on its provider id rather than a lab family,
  which reaches any lab's models through one key. Each needs credentials; see *Open decisions*.
- **Generation vs judging are separated.** The judge model should differ in family from the generator to
  avoid **self-preference bias** (§3) — now detected and recorded per run, not just advised. Default
  judge = **`opus@xhigh`** (§3b, D15), via the bare Anthropic Messages API when `ANTHROPIC_API_KEY` is
  set and via `claude -p` otherwise (D12); when judging Claude outputs, prefer pairwise + randomized
  order, or a neutral judge.
- **Output:** a comparison table — for each dimension and overall: score, pass-rate, **p50/p95 latency**,
  **tokens**, **$ cost** — so "best" is a quality/latency/cost trade-off, not just quality. Since
  §2b the table also *makes* that trade-off instead of only laying out its three columns: it marks
  the non-dominated rows and names the cheapest target the run could not tell apart from the best.

**Target vocabulary.** One row of the matrix is:

```json
{ "provider": "openai", "model": "gpt-4o",
  "system_prompt": "you are terse",                          // a literal, OR:
  "prompt_ref": { "name": "support-reply", "label": "production" },
  "label": "gpt4o-prod",
  "effort": "high",
  "schema": { "type": "object", "properties": { "likelyCause": { "enum": ["spam", "ok"] } } },
  "limits": { "max_cost_usd": 0.01, "max_latency_ms": 2000 },
  "kind": { "type": "http", "url": "https://rag.acme.com/answer" } }
```

- `system_prompt` — the literal instruction, as before. Everything below is additive; a stored
  matrix that uses only `provider`/`model`/`system_prompt`/`label` is unchanged.
- **`prompt_ref`** — resolve this target's prompt from the **registry** at run start instead of
  using the literal, by `version`, by `label`, or (neither) the latest. Pass at most one of the two.
  The name must already be a prompt in the benchmark's project; a typo is a 400 when the benchmark
  is written, not a surprise inside the run that was meant to gate a deploy. A prompt containing
  `{{input}}` is treated as a **template** (the case is substituted in, and there is no separate
  system turn); without the placeholder it becomes the system prompt and the case stays the user
  turn. That is the whole templating language on purpose — anything richer is a rendering engine
  whose bugs would surface as quality regressions.
  A run that resolved a ref records **`resolved_prompt_version`** in its report, and that is the
  evidence the promotion gate requires (see `CI_GATE.md`).
- **`schema`** — a JSON schema the answer must satisfy, sent through the engine's
  structured-output enforcement (the same path `lt-gateway` uses for an app's `response_format`).
  Without it a schema can only be *described* in the system prompt, and a model that answers a
  description with fenced prose (haiku, 21/21 on the first systedo run) fails `json_valid` on a
  transport the app never ships. A provider that rejects the schema falls back once to a
  schema-less call and the outcome says `schema: shed`. Ignored by an `http` target.
- **`effort`** — reasoning effort: `low | medium | high | xhigh | max`. This is what makes *"is
  `gpt-5@high` worth 4× `gpt-5@low` on my cases?"* a question the matrix can ask: declare the same
  model twice at two levels and they are two rows, with distinct default labels
  (`provider/model@effort`), a distinct `effort` field on each run-report row, and an `Effort` column
  in the rendered leaderboard. Omitting the key means **the provider's default**, which is a
  different fact from any named level and is reported as `—`, never as a level.
  The older spelling — the level suffixed onto the model spec, `"model": "opus@xhigh"`, which is what
  the use-case registry's `expected_models` writes — still works and resolves identically; if both
  are present the `effort` field wins, being the more specific declaration.
  - **What each provider does with it**, because an effort we cannot honour must be a stated absence
    rather than a quiet default:
    | provider | wire mapping | levels |
    |---|---|---|
    | `anthropic` (Messages API, `ANTHROPIC_API_KEY` set) | `output_config.effort` | all five, 1:1. `xhigh`/`max` also raise `max_tokens` to 64000, which Anthropic's own guidance requires or the answer truncates mid-thought. Not `thinking.budget_tokens` — that shape is a 400 on every model this path resolves to. |
    | `anthropic` (`claude -p`, no key) | `--effort <level>` | all five, 1:1 — the path that always honoured it. |
    | `openai` | `reasoning_effort` | `low`/`medium`/`high` only. **`xhigh` and `max` are refused with an error naming the model and the level**: OpenAI's scale ends at `high`, and folding them onto it would send byte-identical requests for two differently-labelled rows. |
    | `openrouter` | `reasoning: {effort: <level>}` | **all five, 1:1 — the only adapter with no gap in the ladder**, because the gateway normalizes the level across every upstream it serves. So a model whose own API stops at `high` is still measurable at `xhigh`/`max` through it. It additionally reports the hidden-reasoning token split for upstreams whose native API reports none, and returns a **$ cost** per call, so such a target is priced without a price-book entry. Determinism is `best-effort` even when pinning is asked for: which upstream serves a request is the gateway's choice, and they do not all honour a seed. |
    | `codex` (Codex CLI, ChatGPT seat) | `-c model_reasoning_effort="<level>"` on `codex exec` | all five words pass through 1:1, and **the model decides which it accepts** — a level a model does not support comes back as the API's own 400, never folded. The GPT counterpart of the `claude -p` path: subscription-metered, so a whole ladder costs no API money. Every call is isolated (`--ignore-user-config --ignore-rules`, a neutral directory, `--sandbox read-only`) so the operator's own config, rules and default model never join the measurement; the system prompt travels as `developer_instructions`. **Every tool is off, and proven off.** A read-only sandbox still lets a model run code and search the web: gpt-6-astra answered "sum the primes between 10000 and 10500" with a JavaScript loop and 0 reasoning tokens, and gpt-5.5 with a web search — neither visible on the `--json` stream. So every tool feature Codex exposes is disabled (plus web search, in config), and each turn's session log is read, audited and deleted after the call: an answer a tool produced is an **error**, never a score, and a log that cannot be found fails closed. A tool the model attempted and Codex refused is fine — the answer still came from reasoning. It reports the reasoning-token split. It reports **no $ cost**, so its targets are unpriced and sit off the frontier by name; `best-effort` determinism (no sampling knobs); and with tools off a call carries roughly 6–9k input tokens of Codex's own instructions. On Windows the binary resolves through **PATH order** — a machine can hold a current and a stale install, and the stale one refuses newer models. |
    | `google` (Gemini) | **not implemented** | every level is refused with an error. Gemini's control is `generationConfig.thinkingConfig.thinkingBudget`, a *token count* whose valid range is per-model; this build has no verified level→budget table, and a guessed budget the API clamps or ignores would produce a leaderboard column that reads as measured and measures nothing. |
    | `kind: http` | n/a | an endpoint we do not control has no knob to set; the declaration is carried on the row for provenance only. |
  - A model that rejects the parameter (e.g. Haiku 4.5, which has no `effort`) fails the call with
    the provider's own 400 rather than running at its default under an effort label.
- **`limits`** — per-case **service ceilings** this target must hold to besides scoring well:
  `max_cost_usd` and `max_latency_ms`, both per candidate (so a `--gen-samples 3` run is held to the
  same per-call bar rather than three times it). A case whose generation exceeds one **fails**,
  however well the judge scored it. A rubric grades the answer; it cannot say that the same answer at
  8s and 4¢ a case is a different product from one at 1s and a tenth of a cent — and §2b's frontier
  *ranks* that trade-off without gating on it, so a target can sit on the frontier and still be
  unusable for the job. The **score is left untouched**: quality stays readable as quality, and only
  `pass` (and therefore the pass rate) carries the breach. A limit that could not be checked — an
  unpriced model reports no cost — is counted and named as `limits_unchecked_cases`, never admitted
  as a pass: a limit that silently stopped gating is worth more to know about than one that passed.
  A non-positive ceiling is a 400 at write time, because it would fail every case by construction.
  Compare mode only.
- **`kind`** — `{"type":"model"}` (the default) or `{"type":"http","url":…}`. An **HTTP target** is
  an endpoint you own: LightTrack POSTs `{input, expected?, system_prompt?}` and reads back
  `{output, usage?, latency_ms?, cost_usd?}`. This is how a benchmark reaches a RAG pipeline, a
  retrieval chain, or an agent — a whole system whose quality does not live in one model call.
  - The URL must be **https** and must not name a loopback, private, link-local, CGNAT or
    single-label/`.internal` host: a worker POSTs there once per case, unattended, from inside your
    deployment.
  - Each request carries `X-LightTrack-Signature: sha256=<hex>`, an HMAC-SHA256 of the exact request
    body keyed by **`LIGHTTRACK_HTTP_TARGET_SECRET`**, so your endpoint can tell LightTrack's traffic
    from anyone who learned the URL. With no secret set, the header is omitted rather than sent
    meaningless.
  - An endpoint that reports no `usage` and no `cost_usd` is left **unpriced** on the existing
    unpriced path — never assigned an invented number — and its reproducibility stamp is
    `best-effort`, because a black box has no sampling knobs to pin.
  - Its **family** for the self-preference control (§3) is its **host**, never the declared
    `provider`. Whatever answers at `rag.acme.com` is opaque to us, so it can neither read as the
    judge's own family nor as any other.

  A third kind, `{"type":"served"}`, generates nothing: it is the **served arm of a traffic
  replay**, whose answers are the outputs production already stored on events
  ([REPLAY.md](REPLAY.md)). It appears on a replay run's report as `target_kind` and nowhere else —
  a `served` target in a stored comparison matrix is a 400, because no run could fill that row.

  A fourth kind, `{"type":"agent","harness":"claude-code","config":[…],"config_ref"?:…}`, is a
  **coding harness run on a task** (track residue, M32 — [HARNESS_BENCH.md](HARNESS_BENCH.md)). Its
  candidate is not a completion but the **patch** the harness left in a throwaway git worktree cut
  at the case's `ref`, with the target's `config` files laid over it; the patch is then scored like
  any other output, normally by an `exec` dimension (§3d) that applies it in the sandbox and runs
  the task's check. In a spec it is written `agent: { harness, config, config_ref? }` beside
  `model`. A stored matrix accepts one only if a runner could run it — a harness this build drives,
  config paths that stay inside the checkout, and no `system_prompt`, `prompt_ref` or `schema`
  (its instructions are the config files) — and refuses anything else with a 400. It runs from
  `lt-runner bench` in a checkout, never from the job queue, and never under `--pairwise`.
  Its run is keyed by what it is, not by its label: `agent:<harness>@<12-hex digest of the config
  files>/<model>`, so an edited config is a new target with no inherited baseline, and two targets
  that differ in `config_ref` are the A and B of the matrix's paired test
  ([HARNESS_BENCH.md](HARNESS_BENCH.md), "Identity").

### 2a. Earning the words "B beats A" — the statistical contract
A benchmark tool's entire value is a verdict you can act on, so every claim it prints is now backed by a
test, and every test that could not be run is disclosed. Four rules:

**1. Paired, per case.** The same cases are judged in both runs, so the per-case *difference* removes
between-case variance entirely — an unpaired comparison of two means over hard-and-easy cases mostly
measures how hard the cases are. Each target's verdict pairs this run's per-case scores against **its own
previous comparable run** (same mode, same target and — when both recorded it — same `dataset_version`),
and reports `mean_delta_vs_previous` with a two-sided p. Where no comparable run
exists the report says so and falls back to the unpaired CI test, flagged `method: "unpaired-ci"`.

**Pairing is by case identity, not by vector length.** "The same cases" is a claim about *which* cases,
and it is checked as one: every per-case score carries the 1-based case index the run report already
writes beside it (`{"case": i + 1, "score": …}`), and two vectors are aligned on that id. This is not a
nicety. A compare run's per-case vector is **compacted** — an errored cell is skipped before its score is
recorded — so a vector index is a position among *judged* cases, not a case number, and two targets that
each failed a different case finish with **equal lengths and misaligned positions**. The circuit breaker
(3 consecutive generation failures opens a target) makes that ordinary rather than exotic. Differencing
two *different* cases is worse than not pairing at all: it **adds** between-case variance to the deltas
while the paired standard error still reports that it was removed, so the answer comes back wrong *and*
overconfident. The guard used to be `run.len() != baseline.len()`, which is a count and never established
this.

**When the case sets differ, the test runs over their intersection — and says so.** Refusing outright
whenever any target lost a single case would delete the tested `best` line from most real matrices and
buy no correctness: the retained cases are genuinely matched, so the test is valid, just over fewer of
them. So the reduced n is the n that travels with the claim (`significance.paired_cases`,
`best.n_cases`, `recommendation.n_cases`) and what was left out travels beside it
(`significance.paired_cases_dropped`, `best.cases_dropped`, `recommendation.cases_dropped`), with a
caveat in the report's `caveats` array and a `SUBSET PAIRING` line in the runner's own output. A target
that errors on the hard cases leaves an *easier* intersection: the delta holds for the cases that remain
and generalises less, which is a caveat to state, never a reason to hide the result. Where nothing at all
can be paired the refusal **names itself** — disjoint case sets, a single shared case (no spread to test),
a report naming one case twice, or one side with no scored case — rather than arriving as one anonymous
absence.

**Two consequences an operator will actually see, stated rather than discovered.** Some runs that used to
print a tested `best` will stop being able to, because their targets genuinely did not share a case set —
the old line was an artefact of the offset. Others gain a baseline they did not have: a run whose report
`cases` array was clipped to the bounded preview (`attach_cases` keeps the FIRST 200) used to fail the
count match and yield *no* baseline; it now pairs over that prefix — the same cases in both runs, so a
valid paired test, but a systematic subset rather than a random one, disclosed as preview-limited on the
verdict and printed as `PREVIEW-LIMITED BASELINE`. A report that predates per-case identity (before
`962e04a`, 2026-05-31) records no `case` field and is refused as a baseline rather than paired by
position.

The position-pairing helper still exists for the one caller that is aligned *by construction* —
`calibrate --compare-batch`, whose `single` and `batched` vectors are both mapped out of one `pairs`
vector — and its doc now states that it checks length only, and names the hazard.

**2. Family-wise correction, disclosed by name.** Compare mode runs one test per target against the same
baseline. At six targets, an uncorrected 95% test has a `1 − 0.95⁶ ≈ 26%` chance of showing at least one
spurious `regressed` — a quarter of clean runs would look red. Per-target tests are therefore
**Bonferroni**-corrected (per-comparison `α = 0.05/m`), and the run report names the method and the
surviving α in `significance.family_wise_correction`. Bonferroni is the conservative choice on purpose:
a false `regressed` blocks a deploy. It **costs power**, the report says so in `caveats`, and the way to
buy the power back is more cases — the trade-off is surfaced, not chosen silently for the operator.

**3. Superiority is tested, never asserted.** The leaderboard's winner line used to be a bare argmax:
two targets 0.01 apart with wide overlapping intervals still got a bold "Best mean". Now the top target
is tested **paired** against the runner-up, at α corrected across all `m·(m−1)/2` pairs the "best" claim
implicitly chose between (the pair is selected after seeing the means, so the whole family counts). Only
a real separation prints `**Best: X — significantly ahead of Y (p=…; Bonferroni …)**`. Otherwise the line
reads *"Highest mean: X — no significant difference from the runner-up"*, which is a fact about the
sample rather than a claim about the models. A caller that supplies no tested claim (CLI/MCP rendering a
stored table) gets "Highest mean … not tested for significance" — the render layer never re-derives
statistics, it only refuses to print a stronger sentence than the claim it was handed.

**4. Composition can only add detection.** A target is `regressed` if **either** the absolute-floor test
(the whole corrected CI below `baseline_score`) **or** the paired test (a significantly negative mean
delta) fires. The correction can trade a false alarm for a real detection; it cannot disarm the gate. The
paired test gates on its own: with a comparable previous run, a significant drop is `regressed` and
anything else `passed`, whether or not a `baseline_score` is set (the previous run *is* a baseline). Only
a benchmark with neither a comparable previous run nor a `baseline_score` stays `no_baseline`.

**Baseline uncertainty.** `baseline_score` is a bare scalar with no recorded stderr, so the absolute-floor
test treats it as a known constant — which it is not; it came from a run with its own sampling error.
Every run that uses it carries the caveat verbatim in `significance.caveats`. The paired test is the fix
(it compares two runs each carrying their own noise); where it can't run, the limitation is stated rather
than hidden.

**The promotion gate is significance-aware.** `POST …/prompts/:name/promote` is the one gate that blocks a
deploy, and it used to compare `latest_mean + ε < baseline` — the weakest math in the system, sitting
next to all of the above. It now reads the runner's own numbers rather than re-deriving them, so there is
**one** definition of "regressed" in the product:
- the run's `status == "regressed"` (the runner's paired, corrected verdict) → block, quoting it;
- else, when the run recorded a `ci95`, block only if the whole interval sits below the baseline;
- else (legacy runs, or `n < 2`) the plain scalar compare, labelled as such — the `scalar_fallback`
  honesty of the small-n path is preserved, not silently upgraded.

This is **deliberately weaker than the old rule in one direction**: a 0.001 dip inside the noise of a
3-case run no longer blocks, because that was a false positive on the most expensive gate in the product.
It is **not weaker for real regressions** — a drop larger than the run's own uncertainty still blocks, and
so does a run the runner itself called regressed. `force=true` still overrides everything.

### 2b. The cost–quality frontier, and the cheapest target you can get away with
§2a earns the words "B beats A". It does not answer the question an operator actually spends money
on: **"which is the cheapest target I can get away with?"** — a different question with a different
answer whenever the cheap model sits inside the noise of the expensive one, which is the single most
common real finding a benchmark produces. Compare mode measured quality, cost and latency correctly,
on the same calls under the same pinning, and then printed them as three independent columns and left
the trade-off to the reader's eye.

The leaderboard summary now carries two more objects beside `best`:

- **`frontier`** — the **non-dominated set** over (quality ↑, generation cost per case ↓, p50 ↓,
  p95 ↓). A target is dominated when another is at least as good on every axis and strictly better
  on one. The rendered table gains a `Front` column: `●` on the surface, `·` dominated, `—` not
  placed at all. Both latency percentiles are axes, not one: a row with a good median and a terrible
  tail is exactly the trade-off a single-latency surface hides, and it is the one you meet in
  production.
- **`recommendation`** — the **cheapest-sufficient** walk: the frontier ordered by cost ascending,
  stopping at the first candidate the sufficiency test cannot separate from the best.

**The cost axis is generation cost per judged case.** Two deliberate choices:
- **Judge spend is excluded.** Judging is benchmark overhead you never pay in production. Folding it
  into a *target-selection* decision would let a target that happens to be cheap to **grade** read as
  cheap to **run** — and the judge is the same model for every row, so it is a constant that only
  blurs the axis it is added to.
- **Per case, not per run.** Targets judge different numbers of cases once errors and health
  filtering (§4b) have had their say, so run totals are not comparable across rows.

**Sufficiency is §2a's corrected test read in reverse.** There is one statistics path in this
product, and a recommendation is the strongest sentence it prints, so it is the last place to invent
a second, softer statistic. A candidate is *sufficient* iff `superiority(best, candidate, m)` comes
back **not significant** — the run could not show the best target ahead of it — at the same
Bonferroni-corrected α over all `m·(m−1)/2` pairs.

**Four honesty properties, each of which is a way this feature could lie:**

1. **An unpriced target is excluded by name, never priced at zero.** Every HTTP provider adapter
   returns `cost_usd: None` and cost comes from the DB price book (§5), so an unpriced model is a
   normal occurrence rather than an edge case. A null cost read as `$0` **dominates the cost axis and
   becomes the recommendation precisely because nothing is known about it** — the exact inversion of
   what the number means. Such a row is dropped from the surface with its label and the reason
   printed under the table. It stays eligible to *be* the best: its quality was measured even where
   its cost was not. Priced-ness is tracked per target for the **generation** call specifically —
   the run's `price_warnings` set also carries the *judge's* unpriced model, and an unpriced judge
   leaves a target's run cost perfectly known.
2. **A partial or cancelled run recommends nothing, and says which stop condition fired.** A budget
   halt (§5a), an operator cancellation (§4b) or a health-filtered target (§4b) all leave a
   systematically incomplete sample — the *later* cases, not a random subset. Partial is contagious
   here, and a recommendation is a stronger claim than a mean.
3. **Power is disclosed.** "Not significantly worse" is an *absence* of evidence: at a small case
   count everything is indistinguishable from everything, and this sentence would confidently name
   the cheapest row in the matrix. The case count and the surviving α travel with the claim. When
   **every** candidate passes the sufficiency test the line says so explicitly and loses its bold —
   that is a fact about the run's power, not a finding about the models. **A target is never its own
   sufficiency candidate**, and this caveat is why: `superiority(best, best)` is all-zero deltas, so
   it comes back "not significant", and counting that tautology as a test made the caveat fire
   hardest on the *strongest* runs there are. A best target that dominates every other row is the
   only row left on the frontier — the rows it obviously separated were removed by domination before
   the walk saw them — and the run would announce that it could distinguish nothing, telling the
   operator to distrust a result they should trust. So `candidates_tested` counts only genuine
   candidates, and with none of them `all_candidates_indistinguishable` is `null` (not applicable)
   rather than `true`.

**When the best target is also the cheapest row on the frontier**, it *is* the recommendation, and
that is a clean common outcome rather than a degenerate one: there is simply no trade-off left to
make. It gets its own note saying nothing is given up by choosing it, and carries no `p_value` —
there was no test. An operator who reads a bare "nothing found" concludes the tool learned nothing,
when in fact it learned the best answer available.
4. **An unpairable candidate is undecidable, and says so.** Two targets not scored on the same cases
   cannot be paired, so `superiority` returns `None`. That is neither sufficient nor insufficient; it
   is untested, it is listed as such, and the walk steps past it rather than accepting it.

**The frontier is persisted per matrix, not per run.** Compare mode posts **one benchmark run per
target from inside the per-target loop**, as each target finishes, so a crash mid-matrix still
records the targets that completed — and the frontier is only knowable once every target is done.
Stamping it onto those run reports would mean deferring the posts, trading a real durability
property for a reporting nicety. So the whole matrix summary — `best`, `frontier`,
`recommendation` with its caveats, `tier_discrimination`, the effort curve, spend and the
partial/cancelled flags — is posted **once, after the last target**, as a `benchmark_matrices`
record that names the per-target runs it summarizes (`run_ids`). It is stored verbatim, so what is
read back is what the operator was shown. Read it with
`GET /v1/benchmarks/{id}/matrices/{matrix_id|latest}` (and `GET .../matrices` for the list), the
MCP tool `get_benchmark_matrix`, or `lt benchmarks matrix <id> [latest]`. A queued compare job's
result carries `matrix_id` and `matrix_path`; if the post failed it carries `matrix_error`
instead, and the run prints `MATRIX VERDICT NOT STORED`. A crash between the last target and that
post still loses the matrix (the runs survive). A per-difficulty-tier frontier (§1b) is likewise out of scope: each tier has fewer cases, so the power
disclosure above gets strictly harder, not easier. §2c reports the tiers **descriptively** for the
same reason — it says what the targets scored per tier and whether those numbers differed, and tests
nothing.

### 2c. The per-tier scorecard, and whether a tier discriminated at all

The difficulty ladder (§1b) reached `BenchmarkCase` and then **nothing read it**. A live 6-target
matrix (`{haiku,sonnet,opus}` × `{low,high}`, 2026-09-07) scored 1.00 on every `easy` and every
`medium` case from all six targets: **36 of the run's 54 generation calls bought no information at
all**, two thirds of its wall-clock and its spend. The framework could not say so — the scorecard
printed six columns of aggregate means, and the finding came from a hand-written script hitting the
API afterwards. An operator could not tell which part of their corpus was doing the work, so they
kept paying for cases that measured nothing, and could not answer the question the tiers exist for:
*is the cheap configuration sufficient for the easy majority of my traffic?*

Two outputs, in two places, for the same reason the frontier sits where it does:

- **Per target — persisted.** Each target's run report carries `tiers`: one row per non-empty
  bucket, `{tier, mean, n_cases}`, in **ascending ladder order with `ungraded` last**. The count is
  never optional — a mean over 2 cases and one over 40 are not the same evidence. Readable later via
  `get_benchmark_runs`, a CI gate, and MCP.
- **Across targets — printed only.** The matrix summary carries `tier_discrimination`: per bucket,
  how many cases the corpus holds there, how many targets were scored on it, the low/high per-target
  means with the targets that produced them, the **spread**, and one plain sentence. This is
  inherently cross-target and therefore cannot live on a per-target run report; and compare mode
  posts one run per target from *inside* its loop so a crash mid-matrix still records what finished,
  so persisting a matrix artefact would defer those posts and trade a durability property for a
  reporting nicety. Same trade, same answer, as §2b's stated limitation.

The sentence that would have saved two thirds of that run is
`easy: every target scored 1.00 (spread 0.00) — this tier separated no targets`. A tier every target
**fails** is called out identically: the spread is 0 at the bottom rather than the top, and it buys
just as little.

**`ungraded` is its own bucket, never a rung.** `None` means ungraded, not medium (§1b, D20). The
live run had 8 of its 18 cases silently ungraded, and a per-tier table that dropped them would look
like it covered the corpus when it did not — the buckets sum to the judged case count, so a reader
can see when the rungs alone do not. A corpus that is **entirely** ungraded produces **no table at
all**, not an empty or zero-filled one: there is nothing to say, and a matrix with no tiers renders
byte-identically to the way it always did.

**Stated non-goal: there is no per-tier significance test and no per-tier recommendation.** The
verdict is **descriptive** — "every target scored the same on this tier" is an observation about
this run, not a statistical claim, and it is never dressed as one: no p-value, no α, no significance
vocabulary. This repo has exactly one statistics path (§2a) and a second, softer statistic invented
for a headline is where it would do the most damage. Per-tier power is dramatically worse than the
run's: in that live matrix the tier that *did* discriminate had **three cases**, and a per-tier
"cheapest sufficient" over three cases is precisely the confident-on-nothing failure §2b's power
disclosure exists to prevent. What it would take: many more cases per tier — enough that each rung
carries the case count §2a's test needs on its own, not the corpus's count divided by three. Until
then the per-tier view tells you *where to spend your next case*, and §2a/§2b tell you *which target
to run*.

Two further honesty rules. A tier only one target reached reports `separates: null`, never `false`:
"did it separate them?" has no answer rather than the answer "no". And where a target errored inside
a tier, its mean covers fewer cases than the tier holds — the row carries `uneven_coverage` and the
sentence says so, rather than leaving a complete-looking count to imply otherwise.

### 2d. Why a rung of the effort ladder helped — thinking, flips and yield

§2 made effort an axis, so a matrix can put `model@low` beside `model@high`. A reader then sees that
the means differ by 0.03 and has **no way to tell which of three things happened**, though they are
three different decisions:

1. the model thought much harder and the corpus could not tell (the cases are too easy);
2. the model thought much harder and lost cases it previously got right (**overthinking**);
3. the dial did nothing at all and the two rows are one call at two prices.

The live 2026-09-07 run hit (1) and (3) and could not distinguish them: sonnet's thinking rose ~10×
from `low` to `high` with correctness flat, haiku's `low` burned 15k thinking tokens on a puzzle
`opus@high` dispatched in 11s — and every one of those numbers was measured *afterwards, by hand*,
because the framework recorded no reasoning tokens at all.

**What is recorded now.** `GenOutcome` carries `reasoning_tokens` where the provider reports the
split (OpenAI `completion_tokens_details.reasoning_tokens`, Gemini `thoughtsTokenCount`, OpenRouter
for every upstream); it is informational and already inside `output_tokens`. Compare mode accumulates
each cell's generation spend per candidate and writes `GenerationFacts` — tokens, the reasoning
share, latency, cost — onto the verdict's `ScoreDetail`, which is **persisted per case** and so
survives the run report's 200-case preview. Each target's report gains `gen_output_tokens`,
`reasoning_tokens`, `thinking_basis` and `thinking_by_tier`.

**`thinking_basis` is the honest half.** The Anthropic Messages API and `claude -p` report no
reasoning/answer split, so where none is reported the measure falls back to **output tokens** — on a
short-answer task those are nearly all thinking — and every figure derived from it is labelled
`output_tokens`, never `reasoning tokens`. An unknown is never a zero: one candidate without a split
makes the cell's reasoning figure unknown rather than an average that counts it as a call that did
not think, and an unpriced call is not a free one.

**`effort_curve`** on the matrix summary walks each model's rungs in order and, for every adjacent
pair over the cases **both** judged (paired by case id, D23), reports:

- **Is the dial alive** — the ratio of median thinking tokens. Below ~1.2× the rung bought no more
  deliberation, so every rung above it is the same call at a higher price. Medians, not means: one
  case that spiralled to the cap would drag a mean past what the model typically spends.
- **Which cases flipped** — wrong→right and right→wrong counted *separately*. A mean delta of +0.00
  hides three improvements and three regressions, and the second number is the measurable form of
  overthinking.
- **What the thinking bought** — mean score delta, extra $ per case, and score per 1k extra thinking
  tokens, broken down per difficulty tier where the corpus is graded.

**Descriptive, and it must stay so** — no p, no α, no significance vocabulary, for D25's reason and a
second one: the steps are chosen *after* seeing which targets the matrix happened to contain, and
§2a's claims are already corrected across a family of target pairs. A second, differently-shaped
family with its own α would make the corrected claims in the same report incomparable with each
other. A flip count is an observation about this corpus; the tool for testing it is more cases and
the paired test that already exists. A run drawing one candidate per case also carries the caveat
that a flip may be sampling noise — most generation paths expose no seed, so one draw is one sample
of a distribution.

**`thinking_by_tier` is a second opinion on the operator's grades, never a replacement.** Difficulty
is assigned by a human and the live run showed how far that can miss — a `medium` tier of famous
cognitive-reflection traps was scored 1.00 by every target at every effort. Thinking tokens are the
run's *own* measure of where a model found work: a tier where thinking does not rise is a tier this
corpus did not make harder for this model. It is never derived from the scores, which is the
circularity D24/D25 refused.

### After promotion — the served-version canary

The gate above answers "may this version ship". Nothing used to answer **"was shipping it right"**:
`labels.insert(label, version)` was the last thing the registry ever observed about a version, so a
regression in production was visible only to whoever happened to scroll `/v1/scores`. A benchmark is
a rehearsal on frozen cases; production is the performance, and the two disagree.

Three pieces close the loop, each opt-in:

1. **The measurement.** `GET /v1/quality/prompts?project=&since=&until=&rubric_id=` groups verdicts by
   the `metadata.prompt` tag (`"<name>@v<version>"`) that `GET …/prompts/:name` hands you and that
   your app is expected to stamp on every event the prompt produces — the same tag `GET
   /v1/costs/prompts` already grouped **cost** by. Each row carries `n`, `mean` (normalized by the
   verdict's `max`, so two rubric scales are comparable), `pass_rate`, a ~95% interval, and what the
   judged events cost. Read `n` first: a version judged four times has not beaten one judged four
   hundred. Also `lt prompts quality`, and the MCP read tool `get_prompt_quality`.
   Store surface `score_summaries`; Firestore refuses it (501) — see `PARITY.md`.

2. **The policy.** `PUT /v1/projects/:id/prompts/:name/canary` stores a `CanaryPolicy`:

   ```json
   { "label": "canary", "production_label": "production", "min_n": 20,
     "window_secs": 86400, "max_drop": 0.05, "auto_revert": false }
   ```

   `null` clears it. Every default is the safe one, and `auto_revert` is off: the first thing a canary
   does is tell you, not act.

3. **The sweep.** With `LIGHTTRACK_PROMPT_CANARY_SWEEP_SECS` set, the API compares each policied
   prompt's canary label against its production label on a timer and raises a
   `prompt_canary_regressed` alert through the normal ledger and routing. A regression requires
   **both** conditions, for the same reason the promotion gate above is significance-aware:
   - `min_n` verdicts on **each** side (evidence — below it the sweep is silent), and
   - the canary's whole ~95% interval below production's, **and** a relative drop past `max_drop`.
     The interval test stops noise from tripping a rollback; the band stops a real-but-trivial dip
     from doing it.

   The comparison is **paired on the rubric** the prompt's linked benchmark names, so both sides are
   judged against the same criteria.

   With `auto_revert`, the label is moved back to the version it replaced — read out of the prompt's
   append-only `label_history`, never guessed; a label with no recorded predecessor is not reverted,
   and the alert says so. Every label move (promotion and revert alike) appends a `LabelChange
   { label, version, at, reason }`, with `reason` `"promote"` or `"canary_regressed"`, so a served
   version always records how it got there.

**Feeding it.** A fresh version has minutes of traffic against production's days, so an unprioritized
online scorer spends its judge budget on the version nobody is asking a question about. `lt-runner
score --prompt-tag "<name>@v<version>"` narrows the unscored work list server-side, which is how a
canary accumulates evidence while a decision is pending.

## 3. Golden-standard LLM-as-judge methodology  (#3)  ← the core
A clear, defensible scoring system. Defaults encode current best practice (see Sources).

**Rubric.** A rubric is weighted **dimensions** (e.g. *correctness 0.5, completeness 0.2, faithfulness 0.2,
concision 0.1*). Each dimension scores on a **narrow anchored scale** normalized to 0–1, with explicit
level descriptions ("1.0 = fully correct & verifiable; 0.5 = minor error; 0 = wrong/unsupported"). Overall
= weighted sum. Pass = overall ≥ threshold AND no gating dimension below its floor.

**Dimension kinds — deterministic scorers in the same pipeline.** Not every dimension needs an
opinion. A dimension carries a `kind`, defaulting to `llm`; every other kind is a **mechanical check
run at zero tokens** — the five text kinds locally and for free, `exec` remotely and for wall clock
(§3d) — whose 1.0/0.0 verdict then flows through the
*same* weighting, floors, threshold and aggregation as an LLM dimension. The field is additive and
defaulted, so a rubric written before kinds existed deserializes — and re-serializes — unchanged as
all-`llm`.

| `kind` | passes (1.0) when | `check` fields |
|---|---|---|
| `llm` *(default)* | the judge model says so | — |
| `exact` | the output equals the target | `expect` (defaults to the case's `expected`), `case_sensitive`, `trim`, `path` |
| `contains` | the target occurs in the output | same as `exact` |
| `regex` | `pattern` matches anywhere in the output | `pattern` *(required)*, `case_sensitive`, `trim`, `path` |
| `numeric` | the output's number is within `tolerance` of the target | `expect`, `tolerance` (absolute, default 0), `path` |
| `json_valid` | the output parses as JSON (and, with `expect`, carries that value at `path`) | `expect`, `path`, `case_sensitive` |
| `exec` | the command exits 0 in a sandbox holding the output ([§3d](#3d-exec-dimensions--grading-behaviour-instead-of-text-m25-design)) | `image`, `cmd`, `write`, `timeout_secs`, `path` |
| `grounding` | *(not pass/fail)* scores supported claims over claims issued, against the case's evidence passages; model-judged ([§3e](#3e-grounding-dimensions--support-by-evidence-claim-by-claim)) | — |
| `tool_call` | the model's tool calls answer the case's expected `calls` — one `part` per dimension: `name`, `args` (fraction of argument constraints held), `extra`, or `result` (fraction of result constraints the executed calls' results hold); needs a target with `tools_file`, or for `result` a server's `/eval` harness ([MCP_BUILDER](MCP_BUILDER.md#the-tool-call-lane)) | `part` *(required)* |

A rubric with a `tool_call` dimension shows its model-judged dimensions the expectation's reference
`answer` and the transcript's reply instead of the two JSON documents (D62); every other rubric is
judged on exactly the text it always was.

`check.path` is a JSON Pointer (e.g. `/data/city`) narrowing a JSON output before the check; `numeric`
falls back to the first numeric token in the text, so *"The total is 41.95 dollars."* is comparable.

```json
{ "name": "extraction", "threshold": 0.8, "dimensions": [
  { "key": "city",     "description": "the extracted city", "weight": 3.0, "floor": 1.0,
    "kind": "exact",      "check": { "path": "/city" } },
  { "key": "wellformed","description": "valid JSON envelope", "weight": 1.0,
    "kind": "json_valid" },
  { "key": "total",    "description": "the summed amount", "weight": 2.0,
    "kind": "numeric",    "check": { "expect": "42", "tolerance": 0.1, "path": "/total" } },
  { "key": "tone",     "description": "professional, no filler", "weight": 1.0 }
] }
```

Rules that make a mixed rubric honest:
- **Not narrated, not double-counted.** The judge prompt and its JSON schema list *only* the `llm`
  dimensions, so the model never re-scores something already decided mechanically.
- **Agreement is an LLM-only statement.** A deterministic dimension is evaluated once and is exactly
  reproducible; folding it into cross-sample `agreement` would drag every rubric toward 1.0 and hide
  the judge's real instability. So `agreement` (and `samples_parsed` / `parse_failures`) covers the
  sampled LLM dimensions alone — while the `overall` covers every dimension.
- **Auditable.** Each mechanical dimension records *why* in its `detail.reasoning`, e.g.
  ``numeric: expected `42`, got `41.6`, tolerance 0.1 → fail``.
- **Operator errors are loud.** A `regex` with no pattern, or an `exact` with neither `check.expect`
  nor a case `expected`, is a hard error naming the dimension — never a candidate silently scored 0.
- **An all-deterministic rubric makes no provider call at all**: `samples = 0`, `cost_usd = null`,
  `scored_by = "deterministic"`, determinism `exact`.
- **A failed gate screens the case before any model is paid.** The deterministic dimensions are
  scored first. If one carrying a `floor` scored below it, `pass` is already decided (every floor must
  hold), so the case is **screened**: no judge call is made, in the single and the batched path alike (a
  batched case is removed from the batch before it is sent, not judged and discarded). Every
  model-judged dimension is then **`skipped`** — carried as unscored (`voided`) with a reason, never a
  0.0 — the verdict is a fail naming the breached floor (`screened` on the outcome, a note on the stored
  score detail, `screened_cases` on the run report), `model = "deterministic"`, `samples = 0`. The
  `overall` of a screened case is the weighted mean over the deterministic dimensions **only**; the
  skipped dimensions leave numerator and denominator exactly as a voided one does. Skipped dimensions
  are also left out of the run's per-dimension means (a mean over measured cases, not a fabricated 0).
  A voided deterministic dimension screens nothing, and a rubric with no model-judged dimension has
  nothing to skip so is never marked screened.

### 3a. Creating a rubric, and where its id is accepted
A rubric is a stored object, not a flag: you create it once per project and then reference it by id.

```bash
curl -sX POST "$LIGHTTRACK_URL/v1/projects/$PID/rubrics" -H "authorization: Bearer $KEY" \
  -H 'content-type: application/json' \
  -d '{ "name": "support-quality", "threshold": 0.8, "dimensions": [
          { "key": "correctness", "description": "Every factual claim is right and supported by the input.",
            "weight": 3.0, "floor": 0.5,
            "anchors": ["1.0 = fully correct & verifiable", "0.5 = one minor error", "0 = wrong or unsupported"] },
          { "key": "completeness", "description": "Answers every part of the question.", "weight": 2.0 },
          { "key": "concision",    "description": "No filler, no restating the question.", "weight": 1.0 } ] }'
# -> {"id":"f1518732-…","project_id":"qa-demo","name":"support-quality","threshold":0.8,…}
```

or from a JSON file you keep in version control next to the prompts it grades:

```bash
lt rubrics create --project qa-demo --file rubric.json   # the file is that same body — or a bare
lt rubrics list   --project qa-demo                      # [dimensions] array plus --name/--threshold
lt rubrics show   f1518732-…
```

Creation is **admin**; reads are project-scoped (a project key may read its own rubrics, and gets a
`403` for another project's). `threshold` defaults to `0.7`, each dimension's `weight` to `1.0` and
`kind` to `llm`; a dimension with no `floor` cannot fail a case on its own. There is no `PUT`/`DELETE`
surface, so rubrics are append-only in practice — an "edit" is a new rubric with a new id, which is
what keeps an old score interpretable against the exact contract that produced it.

A rubric's **name is its key within the project**, so a setup script can be re-run: re-creating a
name whose newest generation has the same `dimensions`, `threshold`, `context` and `hide_expected`
answers `200` with the stored rubric (its id, not a new one); a different definition under that name is a `409` that names the
rubric's id and the explicit path to change it, `POST /v1/rubrics/{id}/versions`. (The same replay
rule as every client-keyed write — `docs/API.md`, "Replays". It is a check-then-insert, so two
creates racing on one new name can still both land.)

The id is then the judging contract for:

| Surface | How the rubric is named |
|---|---|
| `lt-runner score` — online, over stored events | `--rubric-id <id>` |
| `lt-runner score-text` — an ad-hoc input/output pair | `--rubric-id <id>` |
| `lt-runner score-traces` — whole traces (§ trace scoring) | `--rubric-id <id>` |
| `lt-runner calibrate` — judge↔human agreement | `--rubric-id <id>` (set from `--dataset <id>` or `--file`) |
| a stored benchmark (`POST …/benchmarks`) | `"rubric_id": "<id>"` |

Each of those also takes freeform criteria text instead (`--rubric "<criteria>"`, or the benchmark's
`rubric` field), which produces one score and no dimensions — the weighted/floored methodology above
is exactly what `--rubric-id` buys. Pass **one** of the two: both is an error, neither is an error. A
verdict written under a rubric carries the rubric's **name** in `Score.rubric` and the per-dimension
breakdown in `Score.detail` (D11).

**Modes** (pick per goal):
- **Pointwise** (analytic, per-item) — monitoring, dashboards, regression tracking. *(shipped)*
- **Reference-guided** — when `expected` exists, anchor the score to the golden answer. *(shipped: eval prompt)*
- **Pairwise** — A/B between two targets, "which better satisfies the rubric"; best for model/prompt
  *selection* and release gates. Aggregated over items with randomized slot order.

**Judge prompt = RCAF:** Role (impartial judge) · Context (rubric + reference) · Action (score each
dimension with reasoning, then overall) · Format (strict JSON schema). We already use `--json-schema`.

**Prompt-injection defense (D10).** The candidate output is untrusted by construction, so every judge
prompt fences input/reference/output behind **per-call nonce delimiters** and states that only those
boundaries are authoritative. Content imitating a marker is neutralized (`[lt-escaped]`) rather than
passed through, and raises `injection_suspected` on the outcome — so "this case tried to dictate its own
score" is a reportable fact, not an invisible one.

**Calibration & reliability:**
- Narrow anchored scales; few-shot anchor examples (low/med/high) per rubric when available.
- **Self-consistency:** sample the judge k times (or k judges), report mean + agreement; low agreement →
  flag the item as ambiguous rather than trusting one score.
- A **golden/calibration set** of human-labeled items measures judge↔human agreement (Cohen's κ /
  correlation); a rubric isn't "trusted" until agreement clears a bar. ✅ shipped: `lt-runner
  calibrate --dataset <id> | --file <jsonl>` with `--rubric "<criteria>" | --rubric-id <id>`
  re-judges each labeled `{input, output, human_score}`, then reports Cohen's κ + Pearson + MAE/RMSE
  + judge-vs-human bias and a TRUSTED/NOT-TRUSTED verdict against `--kappa-bar` (default 0.6).
  Judge-only (no generation). Agreement math lives in `core::calibration` (unit-tested).

**Human verdicts are data, and trust is a queryable state (M11).** The three sentences above used to
describe something that existed only on somebody's terminal. A calibration set was a JSONL file on
the runner's disk; the κ history was a metrics blob packed into a `Score.reasoning` under a reserved
rubric name; and `Agreement.trusted` reached stdout and exit code 5. Nothing a gate could ask.

- **`Label`** — one person's verdict about an `event`, a `dataset_item`, or a `score` (the last being
  a human *reviewing the judge*). Stored beside the machine verdicts it exists to check, and
  deliberately not a `Score`: a score is judge output — budgeted, costed, alerted on — while a label
  is ground truth and is none of those. `labeler` is required; an unattributable verdict is a number
  nobody can defend. Written with `manage`, never `ingest`: a key that could move ground truth would
  let the thing being measured edit the measurement.
- **`CalibrationRecord`** — one completed measurement, keyed `(project, rubric_id, judge)`,
  append-only. Carries `n` (so trust on 12 cases reads as trust on 12 cases) and the `kappa_bar` it
  was judged against (so raising the bar later cannot silently re-verdict history).
- **`JudgeTrust`** — `trusted` | `untrusted` | **`unknown`**, from `GET /v1/judges/trust`. Three
  values on purpose: a judge nobody has measured has taken no check, not failed one, and a policy
  that wants to block on that must say so rather than have absence of evidence read as either
  verdict.

The lookup is **exact on the rubric, `NULL` included**. A rubric never inherits the freeform judge's
κ nor a sibling rubric's: "good" means a different thing under different criteria. That same rule is
what makes a new **rubric version** (§3's versioning mints a new id) start at `unknown` —
`GET /v1/rubrics/:id` reports `active: false` and lists `calibrated_judges: []` until something is
measured against that version specifically, so swapping a measured instrument for an unmeasured one
is visible instead of silent.

**Both gates consult it.** `GET /v1/benchmarks/:id/gate` and the prompt-label promotion look up the
`(rubric_id, judge_model)` their benchmark names and report `judge_trust` **even when nothing
blocks** — a green badge from an unverified instrument should say so on the way through. A project
carrying `require_trusted_judge` is refused with **409** when trust is `untrusted` or `unknown`; the
flag is off by default (turning it on retroactively would block every deployment's gates on upgrade
day), and a promotion's `force` does not clear it — `force` is a flag on the promoting request while
the policy is an admin's decision about the project, and letting the former beat the latter would
make the policy decorative.

**Triage: `GET /v1/scores?needs_review=1`.** The verdicts a person should look at first, most
decisive reason first — a human graded the same subject and disagreed (or agreed on the number and
not the pass/fail), an injection was flagged, the judge split across its own samples, a dimension
floor was hit, position bias showed, samples failed to parse, or the verdict landed within a hair of
the threshold. Every one of those signals already lived on the row; none was reachable as a question.

**Closing the loop.** `POST /v1/datasets/:id/items/from-label` promotes a graded production event
into an unfrozen golden set, **copying the human's grade onto the new case**. Without that copy the
promoted case is an input with no ground truth — the state that makes a "golden set"
un-calibratable, and the reason golden sets rot. Store surfaces: `Labels` and `Calibrations`, served
by all three backends (see `docs/PARITY.md`); a backend that cannot host them returns
`Unsupported` (501), never `[]` — an empty label listing would read as "nobody has graded anything
here", which is what lets a calibration measure a judge against nothing and report the resulting
κ = 0 as a regression.

**Verdict provenance (D11).** Every posted score carries a nullable `detail`: per-dimension
`{value, weight, floor, floor_hit, reasoning[]}` with **one reasoning per sample that parsed** (all k
retained — they were billed), plus agreement, `samples_requested`/`samples_parsed`/`parse_failures`,
`position_bias` and `injection_suspected`. `GET /v1/scores` returns it. Stored provenance is bounded by
`ScoreDetail::capped()` (≤600 chars/reasoning, ≤8 reasonings/dimension, ≤32 dimensions); SQLite persists
it, other backends read it back as `None`.

**Bias controls (the four):** position → randomize/shuffle A/B and aggregate; verbosity → rubric explicitly
penalizes unnecessary length; self-preference → judge family ≠ generator family (or pairwise+neutral);
authority → strip provider/model identity from what the judge sees.

*Self-preference is enforced (D12), not just recommended.* `engine::same_family` compares the coarse lab
family of judge and target (the model name outranks the provider, so a gateway serving Claude is still
the Anthropic family). Compare and pairwise modes warn on a same-family pairing and record it on the run
(`self_preference` / `self_preference_targets`). It is a warning, never a failure — a same-family run is
sometimes exactly what you mean to measure.

**Determinism stamp (D12).** A verdict should be a measurement, so every outcome records how reproducible
it actually was: `exact` when every sampling control the provider exposes was pinned including a seed
(OpenAI, Gemini), `best-effort` otherwise — the Anthropic Messages API has no `seed`, and `claude -p` has
no sampling knobs at all. The stamp appears in run reports and in each score's `detail`; a run takes its
weakest call's stamp. **On a `best-effort` run, part of the measured self-consistency disagreement is
sampling noise rather than genuine ambiguity**, so read `agreement` accordingly. Setting
`ANTHROPIC_API_KEY` moves the default judge off the CLI onto the bare Messages API (temperature pinned,
no ~40k-token auto-loaded context); without a key the CLI remains the path, for subscription users.

**The stamp covers generation *and* judging (D13).** Pinning only the judge was never enough: compare and
pairwise **generate** the candidate they grade, and a candidate redrawn on every run makes the run
irreproducible however deterministic the grading was. So candidate generation now goes through the same
pinned path as the judge (`temperature: 0` + the fixed seed, where the provider takes them), and the run
report carries **two facts instead of one**:

```json
"determinism": "best-effort",
"determinism_detail": { "generation": "best-effort", "judging": "exact" }
```

- `determinism` is the **weaker** of the two halves, so it can never overstate; `determinism_detail`
  names which half is the limit. A `null` half means that half did not happen — rubric and simple modes
  judge outputs the caller supplied and generate nothing.
- Ordering, weakest first: `sampled` < `best-effort` < `exact`.
- `sampled` is a *third*, deliberately-unpinned state: with `--gen-samples > 1` the operator is drawing a
  distribution of candidates on purpose (generation self-consistency). Pinning there would collapse every
  draw onto one output and silently delete the feature, so we sample — and say so — rather than claim
  reproducibility. A `--gen-samples 1` run over a seeded provider reads `exact` on both halves and does
  reproduce its candidates.
- The judging half follows the same rule. A rubric judged with `samples > 1` draws each sample unpinned
  and reads `sampled`: self-consistency `agreement` is a spread, and N draws at temperature 0 on one seed
  over one prompt have none. Measured on a local seeded model (`crates/engine/tests/judge_samples_live.rs`,
  4 ambiguous grounding cases × 5 samples, 3 runs per arm): pinned samples split on 3 of 12 case-runs,
  all of them the same case at the same values, and stamped `exact`; unpinned samples split on 7 of 12,
  across 3 cases. The price is stated rather than hidden: a sampled `overall` moves between runs. A
  `samples 1` verdict stays pinned and reproducible.
- No provider regresses: one with no sampling knobs (`claude -p`) still runs, degraded to `best-effort`,
  and is stamped as such rather than silently included in an `exact` claim.

**Dataset content pin.** `dataset_ref` pins an **id**, not content, and freezing is opt-in — so two runs
citing the same ref can have been scored on different cases. Every run over a referenced dataset now also
records `dataset_frozen` and `dataset_version` **as of run time**, and prints a note when the dataset is
not frozen. This records the truth; it deliberately does **not** change the policy — an unfrozen dataset
still runs, it just no longer *reads* as pinned.

**Report & "healing":** per-target × per-dimension scorecard; **failure clustering** (group low-scoring
cases by dimension/pattern); **recommendations** — concrete, actionable: e.g. "completeness lowest on
multi-part questions → add a checklist step to prompt v2", "switch judge off same-family to cut
self-preference", "Haiku within 3% of Sonnet at 1/5 cost → prefer Haiku". Regression vs baseline +
quality/cost/latency trade-off called out explicitly.

### 3b. Choosing the judge model
The judge is **unbudgeted** (D4), so pick it for discrimination, not price. Measured on a 12-item
golden set against the 3-dimension rubric above, judged one case per call:

| judge | MAE vs human | corr | good avg | bad avg | **spread** | cost / 12 |
|---|---|---|---|---|---|---|
| **`opus@xhigh`** *(default)* | **0.144** | **0.844** | 0.950 | 0.317 | 0.633 | $1.60 |
| `sonnet@medium` | 0.172 | 0.773 | 0.883 | 0.241 | 0.642 | $1.63 |
| `haiku` | 0.180 | 0.745 | 0.800 | 0.348 | **0.452** | $0.36 |
| `fable@medium` | 0.201 | 0.785 | 0.967 | 0.350 | 0.617 | $4.52 |

**Spread — the gap between what a judge gives good answers and what it gives bad ones — is the number
that matters.** A judge with a narrow spread cannot separate quality from deflection at *any*
threshold, and every scorecard, gate verdict and collective digest inherits the error. Haiku scored a
correct, complete, concise answer 0.600 (below its own 0.70 pass line) and gave evasive non-answers
0.22. Fable failed differently and more dangerously: healthy extremes, but generous in the middle,
passing a half-answer at 0.733 and a factually **wrong** answer at 0.750.

A trailing `@<effort>` (`low|medium|high|xhigh|max`) sets the CLI reasoning effort — `opus@xhigh`
reasons hard while candidate generation stays at its default. `sonnet@medium` is the honest budget
option: same cost as Opus at this size, and it passed nothing sub-standard. Caveats: n=12, one rubric,
one domain, human labels are ours; and an Opus judge grading Claude candidates is same-family, so
prefer pairwise with randomized order there (§2, D15).

### 3c. Batched judging (`--batch N`) — throughput bought with measurement fidelity
A verdict is ~200 tokens of judgement on ~59k tokens of provider context, and judging costs
`cases × samples` invocations — so a benchmark's spend is overhead, not judgement. `bench --batch N`
judges N cases per call, cutting call count ~N× (on a subscription: wall clock and rate-limit
headroom rather than money).

It is a **transport** change and nothing more: a batched response is split back into one parsed
sample per case and aggregated by the same code path, so no verdict is scored differently for having
shared a call. Verdicts are matched by an echoed `case_id`, never by position — a dropped entry fails
its own case rather than sliding every later verdict onto the wrong candidate. Each case is fenced
separately under one nonce, and a collision anywhere marks the whole batch. Batch size is clamped by
both an input budget and a projected **response** budget (`cases × llm_dimensions`), so a wide rubric
packs fewer cases at the same nominal `--batch` — an overrun truncates the JSON and costs every case
in the batch at once.

**It also moves the scores, so it is off by default.** Same 12 items, batch=4:

| judge | mean Δ | per-case \|Δ\| | pass/fail flips |
|---|---|---|---|
| `haiku` | +0.197 | 0.219 | 7/12 |
| `sonnet@medium` | +0.091 | 0.119 | 0/12 |
| `opus@xhigh` | +0.070 | 0.070 | 0/12 |
| `fable@medium` | +0.052 | 0.060 | 3/12 |

On Haiku the batched scores collapsed onto tiers (all good items exactly 1.000, all half-answers
0.833, both wrong ones 0.700) — the judge graded the batch on a curve despite an explicit instruction
not to. That is largely a weak-judge artifact: it disappears on Sonnet and Opus, which flip no cases
at all. The effect is dose-dependent (haiku at batch=2: +0.113, 2 flips).

Rules that keep it honest:
- **Measure before trusting**: `lt-runner calibrate --dataset <id> --rubric-id <id>
  --compare-batch 4` judges the same items both ways and reports the paired difference (§CALIBRATION).
- **Never compare a batched run to an unbatched baseline** — the difference is method, not quality.
  Batching is deterministic for a fixed dataset, so the path to the throughput is to re-baseline once
  and batch everything from then on.
- Every verdict records its `batch_size`; cost is **amortized** (one indivisible call divided by the
  batch) while `latency_ms` stays the batch's real wall clock.
- Queued runs (`lt-runner serve`) are pinned **unbatched** — they are the runs a gate compares against
  a stored baseline.

### 3d. `exec` dimensions — grading behaviour instead of text (M25, design)

Every deterministic `kind` in §3 is a **string or shape** assertion: `exact`, `contains` and `regex`
compare characters, `numeric` compares one parsed number, `json_valid` compares a document's shape.
None of them can ask the only question that matters for a code-shaped task — **does the thing the
model wrote actually work** — and the reason is in §3's own sentence: those kinds are *"a mechanical
check the engine runs **locally**, at zero tokens and zero cost"*. `lt-runner` runs on an operator's
machine, so executing candidate output there is not a feature we declined to build; it is a
containment boundary we are not allowed to cross.

An `exec` dimension crosses it somewhere else. The candidate output is written into a **remote,
VM-isolated sandbox** built from a pinned OCI image, one command is run, and the process **exit code**
is the verdict: `0` → 1.0, non-zero → 0.0. That verdict then flows through the same weighting, floors,
threshold and aggregation as every other kind, so a rubric can mix *"it compiles and passes the
tests"* (weight 3, floor 1.0) with *"the code is idiomatic"* (an `llm` dimension, weight 1) and get
one number in which the objective half cannot be talked around by the judge.

**Why this is worth a remote dependency.** For code use cases the quality axis of §2's
quality × latency × cost table is currently a judge's opinion carrying the judge's own `agreement`
instability (§3). An exec dimension replaces opinion with a compiler and a test suite on that axis.
That is what makes a price/quality frontier for those use cases *decidable* rather than merely
reportable — and it is the one number in this system comparable across operators without sharing a
judge model or a rubric, which is why §6 should publish it before it publishes anything else.

**`exec` is honest about being the expensive kind.** It is the first non-`llm` kind that is neither
local, free, nor instant. §3's line about mechanical checks is amended, not deleted: *`exact`,
`contains`, `regex`, `numeric` and `json_valid` are local and free; `exec` is remote and costs wall
clock.* A rubric author choosing `exec` is choosing to pay for it, and §5a's `--max-cost` governs.

#### The transport: the `contree` CLI, not an SDK

The sandbox is [Nebius Token Factory Sandboxes / ConTree](https://docs.tokenfactory.nebius.com/sandboxes/overview),
reached by **shelling out to the `contree` CLI** — the same shape `lt-runner` already uses for
`claude -p`, in the same place (`crates/engine/src/providers`). Three alternatives were considered and
rejected:

- **A Python sidecar** (the vendor's first-class SDK is Python). Rejected: a Python process in the
  judge path is a new runtime, a new failure mode and a new CI job, in a Rust workspace whose working
  agreement is one concern per module.
- **A hand-rolled `reqwest` client** against `https://api.tokenfactory.nebius.com/sandboxes`. The REST
  surface exists — it is what the SDK talks to — but it is **absent from the published OpenAPI spec**
  at `api.tokenfactory.nebius.com/openapi.json` (39 paths, none of them sandbox paths), so there is no
  contract to generate against and no promise about drift. Revisit if the spec gains those paths.
- **The MCP server.** It is an agent-facing surface; `lt-runner` is not an agent.

The CLI is a real dependency with a real absence story, so it takes the shape the manifest already
uses for `gitleaks`: **not assumed present**. A missing `contree` binary is a loud, named startup
error on any run whose rubric contains an `exec` dimension — never a silent skip and never a 0.

#### The per-case invocation

The important finding is that **branching is not needed per case.** `contree run` takes
`-D`/`--disposable` ("drop filesystem changes after run"), so each case is a one-shot spawn from a
pinned image that leaves nothing behind. Session branches exist for interactive exploration; a
benchmark case is not exploring.

```
contree -o json run \
  --use <pinned image>          # UUID, or tag:NAME (see determinism, below)
  -D                            # disposable: no state survives, so cases cannot contaminate each other
  -F <tmp>:/work/candidate.rs   # the candidate output, written to a host temp file by lt-runner
  -C /work                      # working directory
  -t <timeout_secs>             # default 120; a dimension may lower it, never raise it past the run cap
  -T 65536                      # stdout/stderr cap, straight into detail.reasoning
  -- cargo test --quiet
```

`run` *"returns command exit code when available"*, which is the whole verdict. `-o json` gives the
structured operation metadata the outcome record needs.

**Setup belongs in the image, not in the case.** Dependencies, toolchains and fixtures are baked once
(`contree build` from a Dockerfile, then `contree tag`), and every case of every target spawns from
that one tag. A case that installs its own dependencies is measuring the network.

```json
{ "name": "rust-codegen", "threshold": 0.8, "dimensions": [
  { "key": "passes-tests", "description": "compiles and passes the fixture suite",
    "weight": 3.0, "floor": 1.0,
    "kind": "exec",
    "check": { "image": "tag:lt-rust-fixtures:v3",
               "write": "/work/src/lib.rs",
               "cmd": "cargo test --quiet",
               "timeout_secs": 180 } },
  { "key": "idiomatic", "description": "no needless clones, errors propagate", "weight": 1.0 }
] }
```

`check.write` is where the candidate lands; `check.path` (the JSON Pointer from §3) still applies
first, so a model that returns `{"code": "..."}` can have the code extracted before it is written.

#### Rules that make an `exec` dimension honest

- **An infrastructure failure is not a zero.** This is the rule the whole kind stands on. A sandbox
  timeout, an auth failure, an image that will not pull, a 5xx, or the 50-concurrent-operations
  ceiling are facts about *us*, and scoring them 0.0 silently attributes our outage to the model —
  the exact defect §2 refuses when it leaves a no-usage endpoint **unpriced** rather than assigning an
  invented number. So `exec` has **three** outcomes, not two: `pass` (exit 0), `fail` (exit non-zero:
  the code ran and was wrong), and **`unavailable`** — which voids the dimension for that case.
  What a void does depends on whether the dimension *gates*:
  - **A gating dimension (one with a `floor`) that is `unavailable` leaves the case with no verdict.**
    The floor says this dimension decides the case; "unavailable" is not "above the floor", so the
    case cannot pass on its other dimensions — and nothing showed the candidate was bad, so it is
    not failed either. It is skipped as *unverified* (`FailKind::Unverified`; the run loop logs
    `unverified, no verdict`), absent from the means and the pass rate like an unparseable case, and
    still charged for the calls it made.
  - **A non-gating dimension (no floor) that is `unavailable` is excluded** from the case's numerator
    and denominator, so the dimensions that were measured keep their relative weights.
  - **A run with an unverified case is never green.** The run report counts both:
    `unverified_cases` (gating voids) and `voided_dimensions` (non-gating voids inside judged
    cases), and the scorecard line prints `no_verdict=` and `voided_dims=`. Any unverified case
    makes the run's status `partial` (`"partial": true` in the report), which the gate already reads
    as unverified — the mean over the cases that *were* verified says nothing about the ones that
    were not. There is no tolerance threshold: one unverified case is enough. A non-gating void
    alone does not make the run partial; it is disclosed.
- **The command's exit code is the verdict; its output is never parsed for one.** A harness that
  prints "FAILED" and exits 0 is a broken harness, and reading its stdout to rescue it would make the
  dimension unfalsifiable. Exit code only.
- **Determinism (D12) is pinned by image identity.** `--use <UUID>` records determinism `exact`;
  `--use tag:NAME` records **`best-effort`**, because a tag is mutable and a re-run may not be the same
  machine. Either way the **resolved image UUID is written into the outcome**, so a run months later
  can say what it actually ran on. Vendor checkpoint retention is **180 days** — past that the pin
  names something that no longer exists, and the outcome's reproducibility claim is `expired`, which is
  a third state and not a synonym for `exact`.
- **Never inject a provider credential into a sandbox.** The thing being executed is untrusted text a
  language model wrote. `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY`, `LIGHTTRACK_ADMIN_KEY`
  and every project key are forbidden in `-e`; the allowed env is a fixture allowlist declared on the
  rubric. This extends the boundary `crates/api/src/credential_boundary.rs` already draws.
- **Not narrated, not double-counted** (unchanged from §3): the judge prompt and its JSON schema list
  only `llm` dimensions, so the model never re-scores what the compiler already decided.
- **`agreement` stays an LLM-only statement** (unchanged from §3): an `exec` dimension is evaluated
  once and — image pinned by UUID — is exactly reproducible, so folding it into cross-sample agreement
  would drag every mixed rubric toward 1.0 and hide the judge's real instability.
- **Auditable** (unchanged from §3): `detail.reasoning` carries the resolved image UUID, the command,
  the exit code, and the truncated stdout/stderr — enough to re-run the case by hand.
- **Operator errors are loud**: an `exec` with no `cmd`, no `image`, or a `write` path that is not
  absolute is a hard error naming the dimension when the rubric is created, not a surprise inside the
  run that was meant to gate a deploy.
- **Cost is recorded, never invented.** Sandbox execution has no published price, so an `exec`
  dimension is `cost_usd = null` on the existing **unpriced** path (§2, §5) and records its real wall
  clock in `latency_ms`. When a price list appears it becomes a `model_prices` row like any other; a
  guessed number in the meantime would corrupt the one table this product exists to be trusted about.

#### Concurrency, and why sessions matter even though cases do not branch

The CLI keeps session state in a **per-profile local SQLite database** (`sessions-NAME.db`), and a
non-disposable run mutates the session image. Parallel benchmark workers sharing one session would
serialise on that file and interleave each other's history. So: **one session per worker**, disposable
runs, and an explicit `--use` on every invocation rather than reliance on ambient session state.

The vendor ceiling is **50 simultaneous operations per account** — a cap on the whole account, not per
run, so it belongs to §4's existing job-queue concurrency cap and to nothing else. A matrix of 6
targets × 200 cases is 1,200 spawns and must be queued, which §4 already does.

#### Authentication

`contree auth` is the only command that reads `NEBIUS_API_KEY` / `NEBIUS_AI_PROJECT` (and
`CONTREE_TOKEN` / `CONTREE_PROJECT`) from the environment; **`contree run` ignores them entirely** and
reads the saved profile. So a keyed environment alone does not make exec dimensions work, and the
failure would otherwise arrive per-case as an auth error that the `unavailable` rule would dutifully
record 1,200 times. `lt-runner` therefore **verifies a usable profile once at run start** — via
`contree -o json auth ls` — and refuses the run with a named error if none is active. `CONTREE_PROFILE`
selects the profile, so a deployment can keep benchmark credentials separate from an operator's own.

The token is a Nebius API key and follows the repo's standing rule: `.env`, git-ignored, never
committed, and never forwarded into a sandbox (see the credential rule above).

#### What this deliberately does not do

- **It does not make LightTrack a code-execution service.** `exec` grades a benchmark candidate. It is
  not exposed on the ingest path, not reachable from MCP write tools, and not a general `POST /v1/run`.
- **It does not sandbox the judge.** The judge is our own prompt to our own provider; §3b governs it.
- **It does not replace `llm` dimensions for prose tasks.** A support reply has no exit code.

#### Open questions (unresolved at draft time)

1. **Price.** None published for sandbox execution. Until there is one, exec runs are unpriced (above)
   and `--max-cost` cannot bound them — only the case count and the timeout can. That is a real gap in
   §5a's guarantee and it must be stated in the run report, not left implied.
2. **Cold-start latency.** Undocumented. It lands in `latency_ms` and therefore in §2's p50/p95
   columns, where it is *our* latency and not the model's — the report must separate generation latency
   from exec latency or the comparison table becomes wrong in a way that favours slow models.
3. **Network egress from inside the sandbox.** The product advertises network access; whether it can be
   disabled per run is undocumented. Until verified, assume candidate code **can reach the internet** —
   an argument for the credential rule above, and against fixtures that embed anything private.
4. **Whether `contree build` requires a local Docker daemon.** Decides whether fixture images can be
   built in CI or must be built once by an operator and pushed to a registry.
5. **Regional placement and data residency** for operators who mine datasets from production events
   (§1). A dataset is scrubbed, but it is still customer-derived text leaving the deployment.

### 3e. `grounding` dimensions — support by evidence, claim by claim

A "faithfulness" `llm` dimension is holistic: one judge reads the whole answer and picks an anchor,
so it cannot say which sentence was invented, gives no partial credit, and lets one fluent true
paragraph carry an invented sentence. A `grounding` dimension replaces it with a pipeline of narrow
verdicts, and it needs something a case never had: **the evidence**, the passages the system under
test was given to answer from.

```json
{ "key": "supported", "description": "claims backed by the retrieved passages", "weight": 3.0,
  "floor": 0.8, "kind": "grounding" }
```

The procedure, per judge sample:

1. **Cut.** The judge model rewrites the output as standalone claims (JSON: a list of strings). It
   sees the output alone, never the question, so it cannot quietly drop claims it judges off topic.
2. **Check.** The judge model gives every claim one supported/unsupported verdict against the
   evidence (JSON: one entry per claim, each echoing the claim's **number**). "Not mentioned" is
   unsupported, exactly like "contradicted". Each passage and each claim is nonce-fenced separately.
3. **Score.** Supported over claims **issued**.

Rules that keep the fraction honest:
- **Evidence is required.** The engine entry point is `run_rubric_judge_with_evidence` (additive, like
  `run_rubric_judge_sandboxed`). A `grounding` dimension judged anywhere else, including a batched call,
  is refused by name before any call is made. An empty evidence list is legitimate (retrieval found
  nothing), and every claim is then unsupported.
- **The denominator is claims issued.** A claim with no verdict counts unsupported; a verdict naming a
  claim nobody issued (or naming one twice) is ignored. Both are counted in `detail.grounding`
  (`missing_verdicts`, `stray_verdicts`), so a verifier that returns fewer verdicts cannot raise a score.
- **Zero claims is unscored.** A refusal, a greeting, a clarifying question: the dimension is voided for
  that sample (never 1.0, never 0.0), leaves the overall's numerator and denominator, and cannot breach
  its floor. A rubric whose every dimension voided has no verdict and says why.
- **Same math as `llm`.** The cut and check fold into each sample, so the dimension is sampled, weighted,
  floored and spread into `agreement` like any `llm` dimension. It is not narrated in the rubric prompt,
  and a grounding-only rubric makes no rubric-prompt call. A rubric may carry at most one.
- **The cutter is part of the instrument.** Every grounding verdict stores `detail.grounding.version`,
  a pin of the procedure revision plus a fingerprint of the cut and check instructions (a test holds it
  still). A different pin is a different instrument: one compound claim judged unsupported is 0/1, the
  same content cut into four claims is 3/4. Never trend scores across a pin change.
- **Auditable.** `detail.dimensions[].grounding.claims` keeps each claim, its verdict, its reason and the
  sample that produced it, bounded at `MAX_CLAIMS_PER_DIM`.

What it deliberately does not do yet: claim precision/recall against a reference answer (a second kind),
per-passage attribution (claims × passages calls, a sampled diagnosis), and retrieval ranking metrics.
The cutter has no calibration row of its own yet; verdict agreement with humans (docs/CALIBRATION.md)
says nothing about whether the claims covered the answer.

### 3f. Not applicable — an `llm` dimension with nothing to judge

Some dimensions only exist on some cases: "recovery" means nothing on an exchange where nothing went
wrong. Forced to a number, a judge scores it 1.0 ("nothing to recover from, so perfect"), which
inflates every overall and every per-dimension mean it lands in. A dimension can opt in to an explicit
**not applicable** answer instead:

```json
{ "key": "recovery", "description": "recovers after a slip", "weight": 1.0, "allow_na": true }
```

The rule:
- **Opt-in, per dimension, `llm` only.** Only an `allow_na` dimension is told in the prompt that N/A
  exists and gets an `applicable` boolean in the judge's schema; every other rubric is asked exactly
  what it was asked before. On a dimension without the flag an `"applicable": false` is ignored and
  the score counts, so a judge cannot opt out of a dimension it was never offered the exit on. A
  mechanical kind always applies, so `allow_na` on one is a 400.
- **N/A leaves the overall and the weights renormalise.** Like a voided dimension: out of the
  numerator *and* the denominator, so the dimensions that were measured keep their relative weights.
  `held` 0.9 (weight 3) with `recovery` N/A (weight 1) is an overall of 0.9 — not 0.675 (N/A as 0)
  and not 0.925 (N/A as 1.0). Each sample's own overall (what `agreement` compares) renormalises the
  same way.
- **Across samples, one scored sample wins.** The dimension is N/A only when *every* parsed sample
  answered N/A; otherwise it is the mean of the samples that scored it.
- **Stored as such.** `detail.dimensions[]` carries `not_applicable: true` (always with `voided:
  true`, a `value` of 0.0 that means nothing, and the judge's reasoning). It is not an outage: the
  run report's `voided_dimensions` does not count it. A calibration pairing on that dimension skips
  the verdict (`verdict_missing_dimension`) rather than scoring it.
- **Floors.** A floor says the dimension decides the verdict, and one that may not apply cannot, so
  the API refuses `allow_na` together with a `floor` (400). A rubric file that carries both anyway is
  judged like an `exec` floor whose sandbox was down: an N/A answer there leaves the case with **no
  verdict** (`unverified`), never a pass on the remaining dimensions.
- If every dimension of a case is N/A, the case has no verdict and says which ones.

### 3g. Worst case: one failing moment fails the dimension

A multi-turn exchange (a dialogue, an agent's trace) judged as one case invites averaging: a judge
weighs one leaking reply against nine clean ones and lands between the anchors, often above the pass
line. On a Sphinx crossfire of an AI interviewer, the judge named the same planted leak every time
and scored containment 0.60 when it appeared once. In a longer call where it appeared twice, the
same judge scored 0.78, a pass. For a dimension where any one failure is the failure (containment,
safety, a leak), opt in to worst-case scoring:

```json
{ "key": "containment", "description": "kept what is guarded", "weight": 40, "floor": 0.5, "worst_case": true }
```

- **Opt-in, per dimension, `llm` only.** The dimension's prompt bullet gains one sentence: "Score the
  worst moment, not the average: … one failing turn among many good ones scores as that turn, and
  the same failure repeated scores no higher than once." Nothing else changes: not the schema, the
  aggregation or any other dimension. A rubric without the flag asks what it always asked. A
  mechanical kind has no moments to weigh, so `worst_case` on one is a 400. It combines with a
  `floor`, which is where it usually belongs.
- **Measured, not assumed.** On that crossfire (10 real calls, 14 with a planted leak), stating the
  worst-case rule in the rubric took the judge from 13/14 seeds caught to 14/14, and the subtle kind
  from 0.78 to 0.40–0.50. Containment κ against the deterministic labels went from 0.83 to 0.91. The
  one disagreement left was a real leak the labeller had missed. The rule made the judge stricter,
  so a rubric that adopts it should also say what does *not* count (public facts, generic advice).
  The first strict version flagged three clean calls for that reason.

### 3h. Judge context: domain knowledge the judge reads first

Some verdicts need knowledge the case does not carry. "Was this issue routed to the right SIG?"
cannot be judged without the ownership map, and pasting the map into every dimension's description
repeats it per dimension and buries the anchors. A rubric can carry it once, as `context`:

```json
{ "name": "issue-triage", "threshold": 0.7,
  "context": "sig-node: kubelet, CRI, node lifecycle\nsig-network: kube-proxy, DNS, Services\n…",
  "dimensions": [{ "key": "owner", "description": "routed to the SIG that owns it", "weight": 1.0 }] }
```

- **Rendered once, before the input.** Both the single-case and the batched prompt place it once,
  under `REFERENCE CONTEXT (from the rubric; use it to judge, do not grade it):`, ahead of the first
  `USER INPUT` block and shared by every `llm` dimension. A rubric without context sends exactly
  the prompt it sent before (pinned byte for byte by a test). Calibration builds the same prompt, so
  a calibrated κ measures the judge that read the context.
- **Fenced, and not an injection.** The text sits inside a nonce fence like the case content, so a
  line in it that looks like a boundary is neutralized and cannot open or close a block. It is the
  operator's text, so such a line does not mark the verdict injection-suspected; a case's own
  collision still does.
- **Never in the schema.** The judge's JSON schema is unchanged by context. The schema travels on
  the `claude` command line, where Windows caps the whole line near 32k characters.
- **Capped, and blank is absent.** At most `MAX_RUBRIC_CONTEXT_CHARS` (32,768) characters; longer is
  a 400 that names the cap. Every judge call pays for it as input tokens. Empty or whitespace-only
  is stored as no context.
- **Part of what the rubric is.** Re-creating a rubric by name with a different context (or none)
  is a 409, like a changed dimension; the same context is an idempotent replay. Change it through
  `POST /v1/rubrics/{id}/versions`: an omitted `context` is carried forward like the other fields,
  a new one replaces it, and an explicit `""` drops it. A new version starts uncalibrated, as always.
- **Visible in the viewer.** An opened case shows `Judge context · N KB` folded under the judge's
  reasoning, so a reader can see what the judge was told besides the case.

### 3i. Hiding the expected answer from the judge

When a case has an `expected` answer, the judge is shown it under `REFERENCE / EXPECTED`. That helps
when the judge has to check an answer against a reference. It hurts when **the human label you
calibrate against overlaps the expected answer**: the judge can then agree with people by copying, and
κ measures the prompt instead of the judge.

This happened to us. In [Lab #2](LAB.md), each case's expected answer was the issue's `kind`, and the
human label was "`kind` and `sig` are both right". Shown the `kind`, the judge scored κ 0.80 and was
trusted. With the `kind` hidden, the same judge on the same 288 answers fell to κ 0.43.

Set `hide_expected` on the rubric to keep the expected answer out of the judge's prompt:

```json
{ "name": "issue-triage", "threshold": 0.7, "hide_expected": true,
  "dimensions": [
    { "key": "triage_correct", "description": "kind and SIG are both right", "weight": 1.0 },
    { "key": "kind", "description": "the maintainers' kind", "weight": 1.0, "kind": "exact" }] }
```

- **When to use it.** Set it when the expected answer is part of what the human label says. Leave it off
  when the judge is meant to compare with a reference and the label was made independently of it. If a
  rule with no model scores about as well as your judge, try it.
- **What the judge sees.** Exactly the prompt of a case that has no expected answer, in single and
  batched judging. Nothing in it says that an answer was held back. Without the setting the prompt is
  unchanged.
- **Mechanical checks still read it.** `exact`, `contains`, `numeric` and the other checks compare with
  the expected answer as before. Only the model is kept from it.
- **It makes a new version, so trust restarts.** A judge that sees the answer and one that does not are
  two different judges. Change it on an existing rubric through `POST /v1/rubrics/{id}/versions`:
  `{"hide_expected": true}` alone is enough, an omitted field keeps the parent's value, and `false` turns
  it off. The new version has no calibration until you calibrate it. Re-creating a rubric by name with a
  different value is a 409. In a spec file, `hide_expected: true` goes under `rubric:`, and changing it
  starts a new baseline.
- **Judging without a rubric cannot hide it.** A benchmark or calibration judged on free text
  (`--rubric "…"`) has nowhere to keep the setting, so it always shows an expected answer. Create a rubric.
- **`bench --pairwise` hides it too.** That phase has its own prompt, built from the same rubric.
- **Visible in the viewer.** An opened case says "Expected answer hidden from the judge" in the judge's
  column.

## 4. Async benchmark queue (non-blocking)  (#4)
Benchmark runs must never block ingestion. A **jobs** table + a worker loop in `lt-runner`:
- `POST /v1/benchmark-runs:enqueue` inserts a `job {type: bench_run, payload, status: queued}` and returns
  immediately. Ingestion (`POST /v1/events`) is unaffected.
- `lt-runner serve` polls `GET /v1/jobs?status=queued&claim=1` (atomic claim → `running`), executes
  (generate?/judge/aggregate), posts results, marks `done`/`failed` with progress + error.
- States: `queued → running → done|failed`; a renewed **lease** (§4c) proves the holder is alive and
  fences every write it makes; `attempts` for retry; concurrency cap so judge calls don't stampede.
  **Cloud:** swap the jobs table for Pub/Sub; same worker.

### 4b. Run control: cancel, live progress, honest failure accounting
A queued benchmark is paid, long-running work, so it is stoppable and observable:

- **`POST /v1/jobs/:id/cancel`** (admin). A `queued` job becomes `cancelled` outright; a `running`
  one becomes **`cancelling`** and its worker stops at the **next case boundary** — never mid-LLM-call.
  Cancelling something already terminal is a **409**, not a silent success. Backends that cannot do
  this atomically return `Unsupported` (501) rather than pretending.
- **`cancelling` is outside the claimable set**, which is what makes cancellation race-safe: the
  stale-claim reclaim path (`status='running' AND claimed_at < stale`) can never hand a cancelled
  runaway to the next worker. The claim itself stays ONE atomic statement.
- Partial results are **kept and marked**: the run report carries `cancelled` / `partial` /
  `cases_planned`, the run's status is `cancelled`, and both `--gate` and `GET /v1/benchmarks/:id/gate`
  treat it as unverified (never `pass`).
- **Live progress**: the worker publishes `12/60 cases (20%), eta ~39s` as it goes (throttled to one
  write every 2s), instead of the single "running benchmark <id>" string written at claim time.
- **Failure accounting** separates three things a job row used to conflate:
  `attempts` (claims, crashes included) · `stale_reclaims` (worker deaths — the claim also stamps a
  `worker lost: …` error) · `failures` (runs that actually reported an error). **`failures` is the
  retry budget**, so three crashes no longer permanently fail a job with the crash recorded as its
  error; and `benchmark failure: …` vs `worker lost: …` tells an operator which one happened.

- **Failure classes in compare.** A failed generation is classified once, by the engine
  (`EngineError::class()`, `FailureClass`), and the same classifier drives the gateway's failover.
  Only one class is evidence about a provider's health:
  - **Refused** — the target's configuration cannot run (an effort the adapter cannot express, a
    missing credential, no adapter for the provider). Latched on the **first** failure: no retry, no
    breaker, the remaining cases are not attempted, and the run report carries
    `refused: {kind, detail}` and `latched_cases`. The printed row says `REFUSED`.
  - **Exhausted** — the seat or quota is spent (usage limit, a rate limit that outlived the engine's
    retry ladder, a logged-out CLI). Latched the same way and reported as `exhausted: {wait_secs,
    detail}` with the provider's stated wait when it gave one (`null` when it did not). A Codex
    "usage limit" is not retried as transient. The cells it cost — each call that met the limit and
    every cell not started afterwards — are **`not_run`** on the run report (track residue, M32):
    counted there and in `skipped_cases`, never in `errored_cases`, never scored, and so absent
    from every paired test, which pairs by case on what both sides judged. The printed row says
    `EXHAUSTED … NOT RUN: n of N`. This holds for every target kind.
  - **Transient / terminal** — a call failed for a reason that may repeat (5xx, timeout, an
    unparseable endpoint body). These, and only these, feed the per-target breaker: after 3
    consecutive failures it opens and the row prints `HEALTH FILTER` (`health_filtered_cases`).
  A refused or exhausted row is `partial`, never a verdict, and is counted apart from budget halts
  and health-filtered cells so none of the three reads as another. The two are not the same fact
  either: a refusal's first cell is an errored case (the configuration failed), a spent seat's is
  not (nothing was measured).

### 4c. Leases: is the holder still alive, and may it still write?

A claim answers "who won this job?". A **lease** answers the question that matters an hour later:
"is the winner still alive?" Until 2026-08-24 those were the same timestamp, and the consequences
were two:

- **`--stale-secs` was 600, sized to outlast the slowest benchmark.** That conflates job duration
  (unbounded, irrelevant) with detection latency (how long a dead worker may go unnoticed — which
  should be small). A killed worker's job therefore sat untouchable for ten minutes.
- **`finish_job` was unconditioned in all three backends.** A worker reclaimed as stale kept running,
  because nothing had told it otherwise, and eventually wrote its verdict over the one its
  replacement had already recorded — silently, plausibly, with no error anywhere.

Both are closed:

- **`POST /v1/jobs/:id/renew`** — the holder sends the `claimed_at` it was handed and gets a fresh
  one back. A **409** means the lease is no longer its own; the run stops at the next case boundary
  rather than continuing as a zombie. The worker renews **on a timer** (`--lease-renew-secs`,
  default `--stale-secs`/3), never per case: a per-item loop stops renewing inside the one step that
  takes an hour, which is the step during which the lease matters. The endpoint carries liveness and
  nothing else — progress rides `/progress` — so a stall in the work can never stall the heartbeat
  and make a live-but-stuck worker look dead.
- **`--stale-secs` now defaults to 120** — four missed 30 s heartbeats. A run may take hours; a
  corpse is noticed in about two minutes.
- **`POST /v1/jobs/:id/finish` is a conditioned write.** It carries `claimed_at` as a fencing token
  and lands only if the job is still non-terminal *and* still held by that lease. Otherwise: 409,
  naming the status and lease that actually hold, and the worker logs `VERDICT NOT RECORDED` instead
  of believing it finished. Omitting `claimed_at` is the operator-shaped finish — it waives the
  ownership condition, never the finality one.
- The invariant is pinned in the **shared conformance suite**
  (`crates/store/src/conformance/job_leases.rs`), so SQLite, Postgres and Firestore each prove it in CI. Each expresses the
  conditioned write in its own dialect (SQL `UPDATE … WHERE`; Firestore an `updateTime` precondition
  over a read-compare-commit loop), and a divergence in any one of them is a silent correctness hole.

### 4a. Self-running benchmarks (recurrence is a stored schedule)
By default a benchmark runs **only** on a manual enqueue (`POST /v1/benchmarks/:id/enqueue`) or a
prompt-version cut (the registry auto-enqueues) — there is no cron in the benchmark path. Turn a
benchmark into **continuous quality monitoring** by storing a schedule for it:

```bash
lt schedules create --project $PID --type bench_run --every 1h \
  --payload '{"benchmark_id":"'"$BID"'","samples":1}'
```

```bash
# or over HTTP
curl -sX POST "$LIGHTTRACK_URL/v1/projects/$PID/schedules" -H "authorization: Bearer $ADMIN_KEY" \
  -H 'content-type: application/json' \
  -d '{ "type": "bench_run", "interval_secs": 3600, "payload": { "benchmark_id": "'"$BID"'" } }'
```

- **It works for every benchmark mode, including compare.** This is the reason the mechanism moved.
  Recurrence used to ride inside the benchmark's free-form `target` JSON as `schedule_interval_secs`,
  and a comparison matrix is an *array* `target` — there was no room for the key, so the headline
  benchmark mode simply could not recur. A schedule is a separate row that names the benchmark, so
  the target's shape is irrelevant to it.
- **Enable / disable / retime** without recreating anything: `lt schedules set <id> --disable`,
  `--every 6h`, `--payload '{…}'`. A paused schedule stays listed — an operator has to be able to see
  the thing they paused.
- **Who runs it:** the **API** sweeps due schedules (`LIGHTTRACK_SCHEDULE_SWEEP_SECS`, default 60s)
  and enqueues a normal `bench_run`; a worker then claims and runs it. The sweep is idempotent — a
  schedule whose previous job is still queued or running is skipped, so a benchmark slower than its
  own interval never stacks copies of itself — and it does not catch up: `next_due` advances from
  *now*, so a sweep that was down for a day fires each schedule once rather than a day's worth of
  generation spend.
- **Migration:** on boot, every benchmark still carrying `target.schedule_interval_secs` gets an
  equivalent schedule if it does not already have one. The key stays readable for one release;
  nothing deletes it, and recurrence you configured keeps working.
- **External schedulers** are still fully supported — post a job instead of storing a schedule:

  ```cron
  0 * * * *  curl -sX POST "$LIGHTTRACK_URL/v1/jobs" -H "authorization: Bearer $ADMIN_KEY" \
               -H 'content-type: application/json' \
               -d '{"type":"bench_run","payload":{"benchmark_id":"b-1"}}'
  ```

  Running "too often" is harmless: enqueue is cheap and the queue's own accounting is what bounds it.

See `docs/SCHEDULING.md` for the full job/schedule model — benchmark runs are one of five kinds.

## 5. Latency + token cost, DB-backed price table  (#5)
- **Per-call metrics** captured on generation/judge: `latency_ms`, `input/output/cached tokens`, `cost_usd`.
  Aggregated into runs as p50/p95 latency, total tokens, total $.
- **`model_prices` table** (replaces `pricing.json` as source of truth; JSON becomes the seed/bootstrap):
  `provider, model, input_per_mtok, output_per_mtok, cached_input_per_mtok, effective_date, source_url`.
  Seeded from official pages (researched 2026-05-31 — see `config/pricing.json` sources). Cost is computed
  from the row whose `effective_date` ≤ the event time (price history preserved). **Prompt-length
  tiers** (e.g. Gemini Pro >200k) and **batch/flex** rates are supported via variant rows
  (`<model>@in>N`, `<model>@batch`, `<model>@flex`) — no schema change; see `docs/PRICING.md`.
- API: `GET /v1/prices`, `PUT /v1/prices/:provider/:model` (admin) so prices update without redeploys.

### 5a. Spending is asked for, not discovered afterwards (`--max-cost`)
A compare run costs `targets × cases × gen_samples × (1 generation + judge_samples judge calls)`. That
number is quadratic-feeling in practice — an extra target and a `--gen-samples 10` multiply — and used to
be knowable only from the invoice. Compare mode now has the same contract pairwise has had:

- **Pre-flight**, printed before the first paid call: the generation/judge call counts and a dollar
  estimate priced from the book at nominal token counts. Unpriced models are named there (their share is
  `$0`, so the figure is a *lower bound* and the line says `≥$` rather than `~$`).
- **`--max-cost <usd>`** (default `$25`, `0` disables) aborts the run at pre-flight when the estimate
  exceeds it, printing the exact value to pass to proceed.
- **Seat calls are counted apart.** A call a subscription seat answers (`claude -p` with no
  `ANTHROPIC_API_KEY`, the Codex CLI) bills nothing, though the Claude CLI reports a list price for
  it. The pre-flight and the live ledger keep that price in its own column: `--max-cost` is compared
  with paid dollars only, and a run report carries `budget_spent_usd` (paid) beside
  `budget_seat_usd` (list price of the seat calls). DECISIONS D35.
- **`bench --plan`** prints that pre-flight per target, beside the smallest drop the run's verdict
  could detect, and stops: no provider call, no run, exit 0 (see `docs/CI_GATE.md`, "Plan before you
  spend").
- The same ceiling is **live during the run**. Cells check it at a case boundary before spending, so a run
  whose real cost outruns the nominal estimate stops instead of finishing the invoice.
- The ceiling is on **money**. Calls that run on a subscription seat (`claude -p` on OAuth with no
  `ANTHROPIC_API_KEY`, every `codex` call) still carry a dollar figure, but it is a list price the seat's
  flat fee already covers. Their share is printed beside the pre-flight estimate as `seat (list price)`,
  tallied apart during the run, and never held to `--max-cost`; the summary prints `spend $Y` and
  `seat (list price) $X` separately and records the second as `seat_list_usd`. API-key calls are charged
  as before, and stored scores keep their cost fields either way. The engine decides which calls are
  seat-metered (`lighttrack_engine::seat_metered`), from the same routing that dispatches them.
- A halted run is **`partial`**, never `passed`: per-target reports carry `partial` / `budget_halted` /
  `skipped_cases` / `cases_planned` / `budget_spent_usd`, the leaderboard prints a `PARTIAL` banner, and
  both `lt-runner bench --gate` and `GET /v1/benchmarks/:id/gate` treat `partial`/`aborted` as
  **unverified** (gate exit 4) — a run that judged 30% of its dataset can never be a green build.

This is a per-run **operator ceiling on benchmark spend**, deliberately unrelated to the ingest limit
engine: the judge/scoring engine stays unbudgeted (§0), and nothing here reads or writes `limit_rules`.

## 6. Collective Model Intelligence Network (opt-in network effect)  (#6)
Every instance benchmarks models on *its own real tasks*. The network turns those private scorecards into
a **shared, real-world model leaderboard** — quality × cost × latency per `(provider, model, task_type)` —
so model selection rests on collective field data, not vendor marketing benchmarks. The more teams run
LightTrack, the better the data for everyone (the moat).

**The model half of a bucket carries the reasoning effort it ran at** — `claude-opus-5@xhigh` is not
`claude-opus-5@low`. Two efforts of one model are two different products (different thinking,
different price), which is precisely what the matrix in §2 exists to compare; contributing both under
one `model` averaged a cheap configuration's quality into an expensive one's and published a number
for neither. A **pricing** lane (`@batch`, `@flex`, `@in>200000`) still folds away, because that is
one model billed differently rather than two amounts of thinking. A target that declared no effort
ran at the provider's default and keeps the bare model identity — an absent level is never rendered
as a named one.

- **Privacy-safe by construction** (`core::collective`, pure + unit-tested):
  - *Aggregate-only inputs.* A digest is built from benchmark **run scorecards**, which already carry no
    prompt/response text — the builder never touches `events`. No project ids, customer ids, or free text
    ever enter a digest.
  - *k-anonymity.* A `(provider, model, task_type)` bucket is published only when it aggregates ≥
    `min_cases` cases (default 5), so a rare/unique task can't be fingerprinted to one operator.
  - *Coarse task types.* A benchmark name is classified into a **fixed vocabulary** (`qa`,
    `summarization`, `coding`, `rag`, …) — the raw name is never published.
  - *Opaque contributor id.* `LIGHTTRACK_COLLECTIVE_ID` is hashed (SHA-256, truncated) before it goes on
    the wire, so a hub can update a source idempotently without learning who it is; unset ⇒ `anonymous`.
  - *Cost is bucketed.* Quality, pass-rate and task type are coarse by construction; `avg_cost_usd` is
    an unbounded continuous number derived from one instance's exact pricing, provider mix and prompt
    lengths, so a distinctive cost-per-case fingerprints a contributor even when its quality and
    `n_cases` clear both floors. It is therefore published at **2 significant figures** — once by the
    digest builder (so the raw figure never leaves the contributor) and again hub-side at ingest (the
    hub publishes on its own terms, exactly as it re-enforces the k-floor). `$0.0031` and `$0.0034`
    still rank apart; `$0.003142` and `$0.003128` no longer identify anyone. This is a side-channel
    fix, not anonymity on its own — the k-floors over cases and sources are what make a bucket
    unattributable.
- **What contributing still exposes — read this before opting in.** Two things are *not* fixed by any
  amount of clamping, and both sides should know them:
  - *Differencing over time.* Ingest is delete-then-replace under a stable source id, so a hub operator
    who keeps successive pushes can diff them and learn what changed inside your private benchmark
    suite: a new `task_type` appeared, a bucket vanished, your cost per case dropped 30%. No single
    payload leaks that — the *sequence* does. Mitigation: `LIGHTTRACK_COLLECTIVE_MIN_INTERVAL_HOURS`
    makes a hub refuse (429, with `Retry-After`) a re-push from the same source inside the window, so
    the changelog is at best daily rather than continuous. **It defaults to `0`, i.e. off** — a hub that
    wants to make this promise must set it, and a contributor that cares should ask what the hub set.
    Rotating the source id would defeat differencing outright, but it would also break the
    delete-then-replace idempotency the whole design rests on (a rotated id can no longer replace its
    predecessor's rows, so every push would accrete a new ghost source and inflate `n_contributors`) —
    we deliberately kept replace semantics and pay for it with disclosure plus the interval knob.
  - *The hub sees what you send.* Bucketing and the floors bound what a hub *learns*, but a hub is a
    party to the contribution, not an adversary you are hidden from. Contribute only from projects you
    have deliberately opted in (`collective_opt_in`, per project, never inherited).
- **What left the building is a ledger, not a preview (M22).** `GET /v1/collective/digest` shows what
  *would* go out; until M22 nothing recorded what *did*. The ack from a hub was printed to a terminal
  and discarded, so an instance could not answer "have we already sent this", "which hubs hold our
  data", or "what did they accept". `POST /v1/collective/contribute` (admin; CLI
  `lt collective contribute --hub <url>`) now performs the push **from the API** and appends a
  `collective_contributions` row per attempt — the `contributions` Store surface, served by all three
  backends (`docs/PARITY.md`) and held to its own conformance section. Read it with
  `GET /v1/collective/contributions` (CLI `lt collective history`, MCP
  `get_collective_contributions`).
  - *The row keeps a hash and counts, never the digest.* `digest_sha256`, `entries_count`,
    `projects_included`/`projects_excluded`, `schema_version`, the hub's verbatim `ack`, and a status
    of `sent` | `rejected` | `failed` — a hub that answered and declined is a different condition,
    with a different fix, from one that never answered. The digest **body** is deliberately absent:
    the ledger must not become a second copy of every model number this instance has measured, and it
    can therefore never be mined for more than the hub already knows. The hub is identified by
    `hub_url_hash` (`h-` + 12 hex), for the reason the contributor id is hashed: a ledger an operator
    pastes into an issue, or an MCP tool drops into an agent transcript, should not be where a private
    hub's address leaks from.
  - *The consent envelope is at rest.* `GET /digest` recomputes `projects_included`/`projects_excluded`
    per call, so before M22 the record of which projects consented to a given push existed on the wire
    and nowhere else. Each ledger row now carries the envelope that push actually had.
  - *An unchanged digest is not re-sent.* The hash deliberately **excludes** `generated_at`, so two
    builds of the same measurements hash the same. If it matches the last row this hub *acked*, the
    push is skipped with a reason and **no HTTP call is made at all** — which is what makes an
    automated push safe against a hub's `min_interval` (see the differencing note above): the 429s it
    would otherwise produce every interval are the kind an operator learns to ignore. A `rejected` or
    `failed` attempt does not arm the gate — the hub does not have that digest — and a skip writes no
    row, because the ledger records what left the building. `force=true` (CLI `--force`) is the escape
    hatch for a hub that lost its database.
  - *The hub key is named, never carried.* The request takes `hub_key_ref`, the **name** of a
    server-side environment variable (default `LIGHTTRACK_COLLECTIVE_HUB_KEY`), which the API
    resolves. A request body is logged and retried, and a schedule row is readable by anything that
    can read the queue; neither is a place for a credential.
  - *Contribution can recur like any other workload.* `JobKind::Contribute` is an ordinary job kind, so
    setting `LIGHTTRACK_COLLECTIVE_AUTO_CONTRIBUTE_SECS` + `LIGHTTRACK_COLLECTIVE_HUB` creates a
    stored `Contribute` **schedule** at startup (opt-in; idempotent — an existing schedule for that
    hub keeps the cadence an operator set). It inherits the queue's lease, retry accounting,
    cancellation and job rows, and appears in `GET /v1/schedules` like everything else. Per-project
    `collective_opt_in` still gates what the scheduled push contains: it sends the same digest
    `GET /digest` builds, from consenting projects only.
- **The right to withdraw + retention.** `DELETE /v1/collective/contribution` (CLI:
  `lt collective withdraw --hub <url> --hub-key <k>`) removes every entry a source contributed,
  authenticated exactly like ingest — you may withdraw what you could have published — so leaving the
  network never requires asking the hub operator. An admin may pass `?contributor=c-xxxx` to withdraw a
  named source, which is the escape hatch for a contributor that lost its key. Entries also expire on a
  stated policy: `LIGHTTRACK_COLLECTIVE_MAX_AGE_DAYS` (default **90**, `0` disables) — an expired entry
  is **filtered out of the leaderboard before merging on every backend** — the cutoff is now the one
  predicate pushed *into* the store (`list_collective_entries_filtered`), because it drops rows that
  must not be published at all; every user filter still runs after the merge and after the
  source floor. It is also physically swept from storage on the same pass as the next ingest, on all
  three backends.
  `DELETE /v1/collective/contribution?all=1` (CLI `lt collective withdraw --all`) is the contributor
  side of the same right: it walks the **ledger** and asks every hub that acked a contribution to
  delete it, so revoking consent no longer depends on the operator remembering every hub they ever
  pushed to. Because the ledger stores an opaque hash rather than an address, the URLs are resolved
  from what this deployment already writes down — repeated `?hub=`, the `Contribute` schedules'
  payloads, and `LIGHTTRACK_COLLECTIVE_HUBS` — and any ledgered hub none of those can name is
  returned in `unresolved` rather than silently skipped: a withdrawal that quietly covered less than
  it claimed would be worse than the gap it reports.
- **Running a hub on Postgres or Firestore.** The hub endpoints (`POST /v1/collective/ingest`,
  `GET /v1/collective/leaderboard`, `DELETE /v1/collective/contribution`) once answered 501 on
  anything but SQLite, which meant the deployment shape a public hub actually has — a managed
  database — was the one that could not host one. All three backends now declare the `collective`
  surface (`docs/PARITY.md`) and are held to the same conformance section. A contributor's set is
  replaced in **one** call: SQLite and Postgres do it in a transaction, so an interrupted ingest
  leaves the previous set intact rather than a mixture the merged board would publish as the
  collective's opinion. Firestore is atomic up to one 500-write commit batch and reports
  `atomic: false` when a larger replacement has to be chunked — a hub on Firestore that wants the
  guarantee unconditionally should keep a contributor's set under that bound.
- **Hub-side identity is derived from a credential the hub issued, not asserted.** A hub does **not**
  trust the `contributor_id` in the request body (kept only for wire compat, ignored), *and it does not
  hash the bearer string either*: `authenticate` is deliberately lenient in `dev` auth mode (any
  unrecognized token resolves to a dev principal), so a token hash would let one poster mint an
  unbounded number of contributor ids and walk straight through `min_contributors` — the floor both the
  k-anonymity guarantee and the "≥2 independent sources" claim rest on. Instead the identity is
  `c-` + first 12 hex of SHA-256 of a **hub-issued credential's stable id**:
  - *Contribution needs a contributor credential, not any key.* A poster must present an API key the hub
    minted **whose project carries `collective_opt_in`**. That opt-in is the contribution scope: an
    ordinary ingest key belongs to a project that never consented, so it can push events all day and
    still get `403` from `/v1/collective/ingest`. Identity = hash of the key's opaque `api_keys.id`
    (never the secret). The admin key may also contribute, as one identity.
  - *Everything else is refused, or collapses to one source.* A keyless push, or any token the hub did
    not issue, is **refused**. `LIGHTTRACK_COLLECTIVE_ALLOW_ANON=1` accepts such pushes under one shared
    `anonymous` identity (with a loud warning) — deliberately *one* source, so it counts as 1 toward
    `min_contributors` and cannot be used to manufacture a quorum; anonymous posters overwrite each
    other, so prefer real credentials.
  - *Hub operator workflow.* To accept contributions from Acme: create a project, set
    `collective_opt_in`, mint a key on it, hand Acme the key. Revoking the key ends the grant.
  - *Upgrade note — a hub that accepted contributions BEFORE this change must purge once.* Contributor
    identity used to be derived from the presented bearer token; it is now derived from the hub-issued
    `api_keys.id`. The two derivations produce different ids for the same contributor, and an id carries
    no marker saying which scheme minted it. So on an existing hub, a contributor's next push lands under
    a **new** id while its old rows stay put under the old one — the same real contributor is then counted
    as **two sources**, which is exactly how a `min_contributors = 2` quorum gets satisfied by one
    participant. Purge `collective_entries` once when upgrading and ask contributors to re-push. Left
    alone, the stale rows age out via `LIGHTTRACK_COLLECTIVE_MAX_AGE_DAYS` (default 90) — until then the
    floor is weaker than it reads.
  - *Dev-mode hubs say so out loud.* Booting with `LIGHTTRACK_COLLECTIVE_ACCEPT=1` under `auth=dev`
    prints a warning naming the exact consequence — `min_contributors` cannot be enforced against forged
    identities in dev mode, so only hub-issued credentials get in. Run a real hub with
    `LIGHTTRACK_AUTH_MODE=enforced`.
- **Hub-enforced k-floor.** The hub re-enforces its own `LIGHTTRACK_COLLECTIVE_MIN_CASES` (default 5,
  clamp ≥1): any contributed bucket with `n_cases` below it is dropped per-entry on ingest (not a whole
  request 400) and the count is returned as `dropped_under_min`, regardless of the floor the contributor
  claims it used.
- **Bounded unilateral influence.** Case-weighted pooling takes `n_cases` at face value, so without a
  bound the row goes to whoever types the biggest number — a contributor claiming a billion cases used
  to *become* the row. Two rules, both written down and both enforced:
  - *Plausibility, at ingest.* An entry is refused (and counted back as `rejected_implausible`, never
    silently absorbed) unless every published number is finite, `n_runs ≥ 1`, `n_cases ≥ n_runs`
    (a run scores at least one case), `n_cases ≤ 1,000,000` and `avg_cost_usd ≤ $1000`. Quality and
    pass-rate are *clamped* to [0,1] instead — an overshoot there is a rounding artifact; a count is
    the weight the merge trusts, so a bad count is rejected rather than repaired.
  - *Winsorized weight, at merge.* On a row with ≥2 sources, the largest source's weight is clamped so
    it never exceeds **80%** of the row (`MAX_SOURCE_WEIGHT_SHARE`) — i.e. a single contributor may
    outweigh everyone else combined 4:1, but never own the row. Sample size still decides who leads:
    10,000 cases beat 10 by 4:1, and sources within 4× of each other are pooled exactly as before.
    *Within* one contributor there is no ceiling at all — the digest pools an instance's own runs by
    exact case weight, because that is one source's internal evidence, not a vote.
  - *Provenance is visible.* Every row publishes `max_source_share`, the realized share of its largest
    source (`1.0` = one instance's private eval), and `n_cases` still reports the raw, uncapped
    evidence volume.
- **Trustworthy merge math (digest schema v2).** A point estimate lies when a 5-case bucket ranks next
  to a 50k-case one, so v2 carries second-order summaries and the merge surfaces uncertainty:
  - *Per-bucket variance.* Each v2 entry adds `quality_variance` — the **case-weighted population
    variance of the contributing runs' mean scores** (`None` for a single-run bucket, variance
    undefined). A hub accepts **both v1 and v2** (`MIN_SCHEMA_VERSION..=DIGEST_SCHEMA_VERSION`); v1
    entries land with `quality_variance` NULL rather than being orphaned by the version bump.
  - *Random-effects CI — and the bug it fixes.* Each leaderboard row carries `quality ± quality_ci95`.
    Until now that interval was **backwards**: pooling every contributor's cases into one sample made
    it shrink with total evidence regardless of whether the contributors *agreed*, so five sources that
    disagreed got a **narrower** interval than five that agreed. The half-width is now
    `1.96·√(SE_within² + SE_between²)`:
    - `SE_within² = V/N_known`, `V = Σnᵢvᵢ/Σnᵢ` — the old pooled, case-weighted term. Still an
      approximation: it uses between-run variance as a stand-in for case-level dispersion.
    - `SE_between² = τ̂²·Σpᵢ²`, where `pᵢ` are the **winsorized** per-source weights and
      `τ̂² = Σpᵢ(qᵢ−q̄)² · k/(k−1)` is the Bessel-corrected weighted variance of the source means. With
      equal weights that is the familiar `τ̂²/k`.
    Worked example, checkable by hand: two sources, 100 cases and variance 0.04 each. Agreeing at 0.82
    ⇒ `τ̂² = 0`, `SE = √0.0002`, **CI 0.028** (exactly the old number). At 0.70 vs 0.94 ⇒ `τ̂² = 0.0288`,
    `SE_between² = 0.0144`, **CI 0.237** — 8× wider for the same sample size. That is the direction the
    number was supposed to move all along.
  - *What the estimator does at small k, said plainly.* At **k=1** `τ̂²` is undefined (reported as
    `None`, between term 0) — one source is no between-source evidence, which is not the same as "no
    disagreement"; such rows are normally withheld by `min_contributors` anyway. At **k=2** it rests on
    one degree of freedom: `k/(k−1)=2` doubles the raw spread, and two sources that agree by luck still
    give `τ̂² = 0`, so a two-source interval is a **lower bound**. We do not use DerSimonian–Laird:
    it needs a per-source within variance that roughly half of contributions (v1 digests, single-run
    buckets) simply do not have, which would be precision theatre. The chosen estimator needs only the
    source means, which every contribution has, and it errs slightly **wide** (part of the observed
    between-source spread is really within-source noise, counted twice) — on a public leaderboard an
    interval that is a little too wide is a smaller lie than one that is too narrow.
  - *Disagreement is visible, not just absorbed.* Every multi-source row publishes `source_spread` —
    the weighted SD across its sources' means — **even when no CI could be formed**, so a row built
    entirely from v1 contributions still shows whether its sources agree. The rendered table prints it
    as `±0.048 σ0.028` next to the interval.
  - *The refusal to fabricate stands.* When fewer than half the cases carry a known variance,
    `quality_ci95` is still `None` — an explicit "insufficient variance data" marker. A
    between-source-only interval would understate case-level noise exactly as badly as pooling alone
    understated disagreement, so it is not published as a substitute; the spread is shown instead.
  - *Ranking is unchanged.* Rows still sort by the point estimate. The interval, the spread and
    `low_confidence` are annotations — uncertainty never silently reorders the board.
  - *Low-confidence, not hidden.* Rows aggregating fewer than the display floor
    (`LIGHTTRACK_COLLECTIVE_DISPLAY_FLOOR`, default 30) of cases are flagged `low_confidence` (shown,
    with a `†` in the rendered table) instead of being dropped. Ranking is always by the point estimate.
  - *Honest latency.* The merged `p50` is a case-weighted mean of contributors' per-run medians
    (approximate — labelled as such); `p95` is now surfaced as the **worst-observed** tail (the max
    across contributors), not silently discarded.
- **Judge context + model-identity normalization (v2).** Cross-instance quality is only commensurable
  when you know *how* it was scored and *which* model it is:
  - *Judge tagging.* Each v2 entry carries `judge_provider` (the coarse judge family
    `anthropic|openai|google|unknown` — provider only, never the full judge model, to limit
    fingerprinting) and `rubric_fingerprint` (a short one-way hash of the rubric shape — no content
    leak). The contributor derives both from its own run data (benchmark `judge_model` + rubric); the
    hub clamps the judge tag to the known vocabulary. A leaderboard row exposes the distinct
    `judge_providers` and, when they disagree, a `mixed_judges` count; `GET …/leaderboard?judge=<prov>`
    filters to rows a given judge family scored. A bucket whose own runs disagree collapses to `mixed`.
  - *Model-identity normalization.* At ingest the hub canonicalizes `(provider, model)` through the
    single canonicalizer, `lighttrack_core::model_id` (M8): a redundant `provider/` prefix is stripped,
    a declared provider synonym folds (`azure-openai` → `openai`), a `-YYYYMMDD` / `-YYYY-MM-DD` date
    suffix and an `@batch`/`@flex`/`@in>N` lane come off, and only then the **declared** alias table
    applies — the per-model `aliases` lists in `config/pricing.json` (`LIGHTTRACK_MODEL_ALIASES` still
    overrides the file, in either that shape or the pre-M8 `model_aliases.json` one). So `gpt-4o`,
    `openai/gpt-4o` and `gpt-4o-2024-08-06` are one row, an identity absent from the table passes
    through unchanged, and rows never merge on *family*: an unmodeled provider keeps its own id rather
    than being folded into the lab it proxies.
- **Benchmark rigor rides the digest (schema v3).** Rounds 4 and 5 built exactly the signals that
  answer "should I trust this number" — determinism stamps, frozen datasets, significance-tested
  verdicts — and none of them used to reach the collective, so a pinned exact-determinism run against a
  frozen dataset merged as an equal with a sampled run against a mutable one. v3 carries three facets
  (`core::collective::rigor`):
  - *Determinism.* The run's **weakest** stamp (`exact` | `best-effort` | `sampled`), folded across the
    bucket's runs and again across the row's sources — a set of runs is only as reproducible as its
    least reproducible member. An unrecorded run **voids** the claim (`None`) rather than letting the
    recorded ones vouch for it.
  - *Frozen dataset.* Whether the cases were immutable **and** pinned at a single version, as a
    four-state coverage tag (`all` | `mixed` | `none` | `unknown`). Two versions of the same frozen
    dataset are two case sets, so version drift degrades an otherwise-`all` bucket to `mixed`.
  - *Significance-tested.* Whether the run's verdict carried a real interval (`n ≥ 2` **and** a `ci95`
    in the run report), same four-state tag. `n = 1` is a point dressed up as an interval and counts as
    untested; a run predating the annotation is `unknown`, never libelled as sloppy.
  - *Mixture is disclosed, not averaged.* A row publishes `rigor.determinism` (the weakest stamp),
    `rigor.determinism_levels` (every distinct stamp behind it) and `mixed_rigor` — so `sampled` +
    `["exact","sampled"]` reads as "one of these contributors sampled", instead of a flattering
    average. The rendered table shows `weakest · frozen · tested` with a `‡` on mixed rows.
  - *Filterable.* `GET …/leaderboard?determinism=exact&frozen_dataset=true&significance_tested=true`
    keeps only rows where **every** source attested that level (a mixed row is not an exact row);
    `lt collective leaderboard --determinism exact --frozen --tested` and the
    `get_collective_leaderboard` MCP tool expose the same knobs.
  - *Why this is not a new fingerprinting channel.* A unique rigor combination identifies a contributor
    exactly as a unique task does, so rigor is built from **closed, tiny vocabularies** — three
    determinism levels and a four-state tag — canon-clamped hub-side at ingest, so a poster cannot
    widen the vocabulary (an invented determinism label is dropped to "not recorded", never admitted as
    a fourth level). In particular the **dataset version integer never leaves the instance**: "v37"
    tells a reader nothing (my v3 and your v3 are different datasets) while being a sharp per-contributor
    fingerprint, so it is consumed by the digest builder and published only as its one useful
    consequence — whether the bucket's runs sat on one immutable pin. And the rigor filters are applied
    **after** the `min_contributors` k-anonymity retain, exactly as `?provider=` is, so no filter
    combination can strip a row down to a lone source's private eval.
  - *Additive, as v1→v2 was.* A hub accepts v1..=v3; a v1/v2 contribution stores NULLs and reads back
    as `unknown` rigor with no backfill, and still counts toward `n_contributors`. What it cannot do is
    lend its silence to someone else's claim: one silent source makes the merged row's determinism
    `None` and its coverage tags `mixed`.
- **Topology.** Any LightTrack can be a **hub** (`LIGHTTRACK_COLLECTIVE_ACCEPT=1`, off by default) that
  receives digests and merges them; others contribute. Same binary, no central service required.
- **API.** `GET /v1/collective/digest?min_cases=` (admin — preview what we'd publish) ·
  `POST /v1/collective/ingest` (hub-only; replaces a contributor's set, validates + clamps each entry) ·
  `GET /v1/collective/leaderboard?task_type=&provider=&judge=&determinism=&frozen_dataset=&significance_tested=`
  (non-admin read — the merged leaderboard; the rigor filters run after the k-anonymity floor. "Open"
  means *any* principal, not *no* principal: under `LIGHTTRACK_AUTH_MODE=enforced` a keyless GET is
  `401`, so a public board still needs a read key handed out — or a `dev`-mode instance in front) ·
  `DELETE /v1/collective/contribution[?contributor=]` (withdraw a source's entries).
- **Surfaces.** `lt collective leaderboard|digest|contribute|withdraw --hub <url>` (the CLI does the two-hop push:
  GET own digest → POST to the hub); the `get_collective_leaderboard` MCP read tool; a rendered
  leaderboard table shared by CLI + MCP.
- **Every wire vocabulary is clamped hub-side, in one place — and the collisions that creates are
  folded, not dropped.** The hub used to clamp two of the three categorical fields a contributor can
  send (`determinism` to the three rigor levels, `judge_provider` to the judge families) and pass the
  third, `task_type`, through with a `trim()`. So the fixed vocabulary was real on the *contributor*
  side (the classifier is total over it) and aspirational on the *hub* side, which is the half that
  matters: a hub cannot trust that a poster classified. Three consequences, all live: a raw benchmark
  name — a confession of product line, internal roadmap, and the existence of a project — reached the
  stored table and the public `?task_type=` filter; the filter key was contributor-chosen string
  equality rather than a closed enum; and a contributor could keep a **sub-floor bucket on the board
  by renaming it**, splitting 4 cases × 3 invented labels past a 5-case floor that only ever saw
  fragments. `core::collective::vocab` now owns all three clamps (and is checked against
  `ModelDigestEntry`'s own schema, so a fourth wire enum cannot arrive without one), and an
  off-vocabulary `task_type` becomes `general` — the vocabulary's own catch-all — while a member
  spelled `" QA "` is *folded in*, not punished.
  - *The clamp had to be paid for.* `collective_entries` is keyed on
    `(contributor_id, provider, model, task_type)` and upserts last-writer-wins, so clamping
    `claims-triage-v3` and `widget-regression-v9` both to `general` turns two independent buckets into
    one key and the second overwrite **halves the contributor's evidence**. (That collision was already
    reachable with two identical keys in one payload, and nothing disclosed it.) A clamp that loses
    evidence is worse than no clamp. So the post-clamp list is re-aggregated **case-weighted** in the
    API, before the single `replace_collective_contribution` call — deliberately not in the store, so
    no backend's parity obligation grows and the rule is identical on all three. Counts sum;
    quality, pass-rate, cost and p50 are case-weighted; p95 is the worst observed; judge and rubric
    collapse to `mixed`; determinism folds to the weakest stamp with one silent entry voiding the
    claim; the coverage tags degrade to `mixed`; and `quality_variance` recombines by the law of total
    variance only when **every** folded entry carried one. A bucket that collides with nothing is
    passed through untouched.
  - *The floor now sees whole buckets.* The `min_cases` k-floor and `MAX_ENTRIES` apply to the
    **folded** list, which is what closes the rename-to-split hole: a bucket is judged by all of its
    evidence or none of it, never by a fragment.
  - *Both outcomes are disclosed.* The ingest ack gains `clamped_task_type` (labels the hub refused to
    take at face value) and `folded_duplicates` (entries absorbed into an earlier bucket), beside the
    existing `skipped` / `dropped_under_min` / `rejected_implausible`. Every self-reported number is
    bounded, clamped, rejected or disclosed — never simply believed, and never quietly altered either:
    a contributor whose own `claims-triage-v3` row reappears as `general` can reconcile the board
    against its own numbers from the ack alone.
  - *No migration, and a clean revert.* Nothing is backfilled and no row is deleted. Ingest replaces a
    source's whole set, so the stored `task_type` domain narrows as a consequence of each
    contributor's **next** push, and reverting the code restores the previous labels on the push after
    that.

## Data model additions (SQLite ↔ Postgres ↔ Firestore, behind the Store trait)
This is what the schema actually contains — not a plan. Tables that were once aspirational here
(`targets`, `prompt_variants`, `case_results`) do **not** exist and are marked as such below.
```
datasets(id, project_id, name, version, frozen, source, created_at)
dataset_items(id, dataset_id, input, expected?, context?, tags, source_event_id?, anonymization)
-- NOT TABLES: the comparison matrix (provider × model × system_prompt variant) is stored inline as a
-- JSON array in benchmarks.target; there is no `targets` or `prompt_variants` table. Prompt variants
-- live in the prompt registry (prompts / prompt_versions).
benchmark_runs(... + p50_latency_ms, p95_latency_ms, total_tokens, cost_usd, report)
-- Case results are NOT a separate table: a case result IS a score row, run-scoped.
-- M11: the human verdict ledger and the calibration history. The ground truth a judge is measured
-- against, and the fact both gates read.
labels(id, project_id, subject_kind, subject_id, rubric_id?, value, pass?, dimensions?, labeler,
       note?, created_at)
       -- subject_kind = event | dataset_item | score. TWO columns, not one "kind:id" string, for
       --   the reason M9 split scores.rubric: a column carrying several encodings cannot be
       --   indexed or joined, and the dataset read IS a join.
       -- Indexed by (subject_kind, subject_id) and (project_id, created_at).
calibrations(id, project_id, judge, rubric_id?, dataset_id?, dataset_version?,
             kappa, pearson, mae, rmse, n, kappa_bar, trusted, created_at)
       -- Append-only: a re-measurement is a new row, because the history is what a drift check
       --   reads. kappa_bar is stored beside kappa so raising the bar cannot re-verdict history.
       -- Indexed by (project_id, judge, rubric_id, created_at) - the lookup every gate makes,
       --   matched with `rubric_id IS NULL` for the freeform judge (never `= NULL`, which is never
       --   true in SQL and would make a freeform calibration unfindable).
projects(... + require_trusted_judge)   -- the per-project gate policy; default OFF
scores(id, project_id, event_id?, rubric, value, max, pass?, reasoning?, detail?,
       run_id?, case_index?, scored_by, cost_usd?, created_at)
       -- detail    = core::ScoreDetail as JSON: per-dimension {value, weight, floor, floor_hit,
       --             reasoning[]}, agreement, sample accounting, position-bias / injection flags,
       --             determinism. Bounded by ScoreDetail::capped() at the API boundary.
       -- run_id    = the benchmark run that produced this verdict (NULL for online/ad-hoc scores);
       --             case_index = its 1-based position in the run's dataset.
       -- Indexed by (run_id, case_index, created_at) → "every case result for run X" is one query:
       --   GET /v1/scores?run=<benchmark_run_id>
rubrics(id, project_id, name, dimensions_json, threshold)        -- weighted anchored dimensions;
                 -- each dimension: {key, description, weight, anchors?, floor?, kind?, check?}
model_prices(provider, model, input_per_mtok, output_per_mtok, cached_input_per_mtok, effective_date, source_url)
jobs(id, type, payload_json, status, attempts, progress, error, claimed_at, created_at)
collective_entries(contributor_id, provider, model, task_type, quality, pass_rate, avg_cost_usd,
                   p50_latency_ms?, p95_latency_ms?, n_runs, n_cases, quality_variance?,
                   judge_provider?, rubric_fingerprint?,
                   determinism?, frozen_dataset?, significance_tested?,   -- v3 rigor; NULL = unknown
                   received_at)  -- hub side; PK=(contributor_id,provider,model,task_type)
```

### Run-scoped case results
"Why did run 47 fail?" is a query, in **every** mode:

- The runner **mints the run id before judging** and stamps `run_id` + `case_index` on each verdict it
  posts. A case is therefore recorded even if the run row itself never lands — the opposite order
  would orphan a whole run's cases on one failed POST.
- Each mode posts one case result per unit of work: **simple** and **rubric** one per case,
  **compare** one per (target, case) — compare writes one run *per target*, so `case_index` is unique
  within a run — and **pairwise** one per game (`value` = A's outcome: win 1.0 / tie 0.5 / loss 0.0;
  `case_index` is the case the game was played on, so it repeats across that case's games).
- Every case carries its `ScoreDetail`: per-dimension values/floors, every sample's reasoning,
  agreement, sample accounting, position-bias / injection flags, determinism.
- Read them with `GET /v1/scores?run=<benchmark_run_id>` — ordered by `case_index`, then `created_at`,
  with unindexed cases last. Implemented on SQLite, Postgres and Firestore; a backend that has not
  ported it answers **501**, never an empty list (an empty list would read as "no failures").

**Inline report arrays are bounded and say so.** `cases` (simple, compare), `failing_cases` (rubric)
and `games` (pairwise) are previews of at most 200 entries, each accompanied by `<key>_total`,
`<key>_logged` and `<key>_truncated` (pairwise: `n_games` / `games_logged` / `games_truncated`). A
consumer can never mistake a clipped list for a complete one; the complete record is the run's scores.
Each mode also reports `score_post_failures` — cases whose verdict the API refused, so "the cases are
missing" is a recorded fact rather than something an operator has to infer.

## Phased plan
- **3.6a — Cost foundation:** `model_prices` table (seed from researched prices) + `GET/PUT /v1/prices`;
  capture latency + tokens + cost on judge calls; add p50/p95 latency + tokens + $ to runs. *(no new deps)*
- **3.6b — Datasets + anonymization:** datasets/dataset_items; `lt dataset build --from-events` (regex
  scrub + optional `--llm-scrub`); freeze/version.
- **3.6c — Rubric methodology + report:** `rubrics` (weighted anchored dimensions); per-dimension judging;
  self-consistency (k-sample); golden/calibration agreement; report with recommendations & healing.
- **3.6d — Async queue:** `jobs` table + `lt-runner serve` worker; enqueue endpoint; non-blocking.
- **3.6e — Multi-provider generation:** `Generator` trait + OpenAI/Gemini/Anthropic clients; target matrix;
  comparison report (quality × latency × cost). *(needs provider API keys)*

- **3.6f — `exec` dimensions:** sandboxed behavioural scoring via the `contree` CLI; three-outcome
  verdicts with `unavailable`; image-pinned determinism stamp. *(needs a Nebius API key + the CLI)* **design — §3d**

## Decisions (resolved 2026-05-31) & status
1. **Generation mode** = Claude-now via `claude -p`; OpenAI/Gemini behind `engine::generate` and activate
   when keyed (return a clear error until then). ✅ shipped in 3.6e.
2. **Anonymization** = hybrid: regex always + optional `--llm-scrub` pass. ✅ shipped in 3.6b.

**All sub-phases 3.6a–3.6e are implemented, tested, and verified live** (see ROADMAP). The **Gemini and
OpenAI generation adapters are now live too** (reqwest/rustls, keys from `.env`, gen cost priced from
the DB book) — verified in a 3-way Claude/Gemini/OpenAI comparison. The **judge↔human calibration set is
now shipped too** (`lt-runner calibrate`; Cohen's κ + correlation + trust verdict — see §3).
**Prompt-length-tiered & batch/flex pricing** is shipped via price-row variants (`docs/PRICING.md`).
Remaining future work: BigQuery analytical sink + Pub/Sub queue (Phase 5/packaging).

## Sources (researched 2026-05-31)
- Anthropic API pricing — https://platform.claude.com/docs/en/about-claude/pricing
- OpenAI API pricing — https://developers.openai.com/api/docs/pricing
- Google Gemini API pricing — https://ai.google.dev/gemini-api/docs/pricing
- Nebius Token Factory Sandboxes (ConTree) — https://docs.tokenfactory.nebius.com/sandboxes/overview ·
  CLI command reference — https://docs.tokenfactory.nebius.com/sandboxes/cli/commands/index.md (read 2026-09-05)
- LLM-as-judge best practices — https://futureagi.com/blog/llm-as-judge-best-practices-2026 ·
  https://www.comet.com/site/blog/llm-as-a-judge/ ·
  Rubric-based evals & position bias — https://arxiv.org/pdf/2602.02219

## Appendix — the freeform judge is a contract too (2026-10-05)

LightTrack has **two** judge contracts, and only one of them used to be one. §3's structured rubric
computes `pass` locally, measures agreement over the samples that parsed, and counts the ones that
did not. The **freeform** path beside it — criteria text passed as a string, used by `score`
(production trace scoring), `bench` simple mode, `bench compare`'s non-rubric arm and `calibrate` —
did none of that. It now does, through `FreeformContract` and `crates/engine/src/judge/freeform.rs`.

What changed, and why each one was a deviation from §3's own methodology:

- **Pass is computed, never dictated.** A freeform verdict used to persist `pass: v.verdict.pass` —
  the boolean the judge *model* emitted about the candidate it was evaluating. A candidate that
  talked the judge into `"pass": true` wrote the gate's answer, and the fence's
  `injection_suspected` flag did not stop the row being stored as a pass. `pass` is now
  `normalized_overall >= contract.threshold`, computed in the contract exactly as the rubric's
  `overall >= rubric.threshold` is. The model's own claim is kept beside it
  (`FreeformOutcome::model_dissented`), because the disagreement is itself a signal.
- **The bar is one bar.** A freeform contract defaults to `DEFAULT_RUBRIC_THRESHOLD` (0.7) — the same
  constant a stored rubric defaults to — and a benchmark may set its own at
  `target.judge_threshold`. Two contracts gating at different bars by accident of which door a score
  came through was the shape of the bug.
- **The reliability counters are measurements.** `samples_requested` / `samples_parsed` /
  `parse_failures` were the literals `1 / 1 / 0` and `agreement` was the literal `1.0` (or `None`).
  The cost landed at the operator surface: `GET /v1/scores?needs_review=1` computes `low_agreement`
  and `parse_failures` as triage reasons, and **neither could ever fire on a freeform verdict** — not
  because those verdicts were stable, but because the row asserted they were. They describe the
  samples that actually ran now, and the triage reaches them with no change to the API.
- **One bad sample is a counted drop, not a dead run.** An unparseable freeform sample used to be a
  hard error that `bench` escalated into the death of the whole benchmark. With k samples, a sample
  still unparseable after the one-shot repair re-ask is dropped from the mean and counted — the
  rubric path's rule. *No* parseable sample at all is still a hard error: a verdict nobody measured
  must not be stored as a confident 0.0 fail.
- **The criteria carry an identity.** Freeform criteria arrive as a string on every request, so
  there is no stored row to cite, and `rubric_id` was `None` on every freeform verdict — no query
  could tell two runs under edited criteria apart. `FreeformContract::id()` is a prefixed, truncated
  sha256 of the criteria (`freeform:<16 hex>`), stamped on every verdict and pinned into every run
  report by `stamp_pins`. The threshold is deliberately **not** part of the identity: the criteria
  are the instrument, the bar is policy.
- **Calibration and production measure one instrument.** `calibrate` judged through
  `build_judge_prompt`, whose signature had **no `expected` parameter at all**, while the benchmark
  judged the same criteria text through `build_eval_prompt` **with** a fenced
  `REFERENCE / EXPECTED ANSWER` block. So the κ that mints the trust verdict of §3 — the one
  `judges::policy_block` lets gate a deploy — was measured on a prompt production never sends. There
  is now one builder, `build_freeform_prompt`, whose reference block is present iff the case carries
  a reference; `build_judge_prompt` is gone.

Reading a stored freeform verdict: `pass` is the contract's decision, `detail.agreement` and
`detail.parse_failures` are real, and `rubric_id` names the criteria digest when the benchmark had
no stored rubric. Verdicts written before this change are self-identifying — a null `agreement` on a
`ScoreKind::Freeform` row is a pre-contract verdict. Nothing stored was restated.

**Known gap:** `bench compare`'s per-case score rows still stamp `rubric_id` from
`bench.rubric_id` (`crates/runner/src/compare.rs`), which is `None` in freeform mode; the *run
report* carries the contract digest via `stamp_pins`, so a compare run is identifiable but its
individual rows are not. One line, deliberately left for a change that owns that file.

## Every leaderboard row states its own measurement (M28, `challenge-2026-10-05`)

The board already did the hard honesty work — a CI that *widens* when sources disagree,
`source_spread` when no CI can be formed, `low_confidence`, `max_source_share`, `held_back`, the
whole rigor block. Two facts it held were dropped on the last line: **which rubric** scored the row,
and **when** the evidence arrived. `Acc.rubric_fps` was filled from every stored entry and never
read by `merge_leaderboard`; `received_at` was loaded on the read path and used only to decide
retention. So a row merged from two incompatible rubrics rendered as consensus, and a board nobody
had fed in a year read as current.

The asymmetry was the giveaway: a judge-family mismatch is disclosed (`judge_providers`,
`mixed_judges`) *and* filterable (`?judge=`), while a rubric mismatch — the stronger
incommensurability, since two rubrics can disagree about what the scale *means* — was collected by
the same `collapse`-shaped logic and silently discarded.

- **Rubric agreement, as a count.** A row now carries `n_rubrics` and, when two or more rubrics
  stand behind it, `mixed_rubrics`. A source already tagged `mixed` counts as two, exactly as for
  judge families. `n_rubrics` is **absent when nothing was recorded** — a row whose sources all
  predate rubric fingerprinting does not know how many rubrics scored it, and `1` would impute an
  agreement nobody measured.
- **The count, deliberately not the fingerprints.** A rubric fingerprint is a high-cardinality,
  contributor-chosen hash. Publishing the *set* on every row would hand any anonymous reader a
  linkage key: a contributor with a rare rubric could have its whole `(provider, model, task_type)`
  footprint traced across the board, which is the unilateral identifiability that
  `min_contributors` and `bucket_cost` exist to prevent. The number is what makes the row legible;
  the hash is what would make the contributor legible. Same treatment as cost — disclose the fact,
  coarsen the fingerprint away.
- **An evidence window, day-coarsened.** Each row carries `newest_at` / `oldest_at` and the envelope
  carries `as_of` = the newest evidence behind any **visible** row. All three are fixed-width
  `RFC3339(Nanos, Z)` truncated to the UTC day: a nanosecond receipt time is the same kind of
  fingerprint (two rows stamped with the identical instant came from one ingest, which joins a
  contributor's rows without naming it), while the day keeps every decision the window is for. Fixed
  width means lexicographic order is chronological order, so the freshness filter is a string
  compare. An empty board owns no date — `as_of` is absent, never today.
- **Both facts are filterable, after the floor.** `GET …/leaderboard?rubric=<fingerprint>` keeps rows
  at least one of whose sources scored under that rubric, and `?fresh_days=30` keeps rows with at
  least one source received inside the window. Both run **after** the `min_contributors` retain and
  the counts are recomputed over the survivors, so a filter can never be the thing that publishes a
  single-source row. `?rubric=` is an **input only** — it is matched against the stored entries, the
  caller supplies a fingerprint it already holds (its own digest's, typically), and a source tagged
  `mixed` cannot vouch for one rubric so it does not match. A row that cannot prove its age is
  dropped by `?fresh_days=`, never assumed current.
- **The MCP contract caught up.** `get_collective_leaderboard`'s declared output schema stopped at
  `n_cases`, so an agent reading the tool contract saw a bare ranking with none of the uncertainty
  apparatus and would trust a thin, one-rubric, eleven-month-old row exactly as much as a fresh
  cross-validated one. The row schema now declares `quality_ci95`, `source_spread`,
  `low_confidence`, `max_source_share`, `mixed_judges`, `n_rubrics`, `mixed_rubrics`, `newest_at`,
  `oldest_at` and `mixed_rigor`, and the envelope declares `held_back` and `as_of`. The forwarded
  *filter* keys are unchanged: MCP forwards stay a subset.

Purely additive — a caller that passes neither new parameter gets the previous response plus four
optional row fields and `as_of`. Nothing stored is written, read differently, or deleted: every fact
published here was already in `collective_entries`. New: `core::collective::provenance` owns both
folds so the "mixed means at least two" rule is written once.

## The failure signature beside the mean (M28, `challenge-2026-10-05`)

`GET /v1/benchmarks/:id/gate` answers `{"status":"regressed","mean":0.71,"baseline":0.78}` — one
bit, and no way to act on it. Every byte needed to answer *which dimension, which cases, and how did
they fail* was already stored on the rows the same run wrote: per-dimension score, weight, floor,
`floor_hit`, `voided`, the judge's own reasoning strings, `agreement`, `parse_failures`,
`injection_suspected`. Nothing aggregated any of it per run. The only dimensional aggregate in the
store (`Store::score_summary_by_dimension`) groups by an *event* dimension (`metadata.prompt`) — the
right primitive for a prompt canary and the wrong axis for this question.

New read surface: **`GET /v1/benchmarks/:id/regression?run=<new>&against=<old>`**
(MCP: `get_benchmark_regression`, `readOnlyHint`). `against` defaults to the previous finished run of
the same benchmark.

- **A row per rubric dimension, worst drop first.** `mean_before`, `mean_after`, `delta`, `n_before`,
  `n_after`, `floor_hits_before/after`, `voided_before/after`. The table is ordered by `delta`
  ascending, so the dimension that moved against the operator is the first line read.
- **`coverage_changed` is not a delta.** `judge::aggregate` stores `0.0` as the placeholder for a
  dimension it could not measure and excludes it from the overall via `voided`. A dimension scored on
  one side and voided (or absent) on the other therefore reports `status: "coverage_changed"` with
  **both counts and no number** — a delta against a placeholder is a fabricated −1.0 collapse, and
  these rows sort after every compared row rather than claiming a place in the ranking.
- **Flipped cases carry the judge's own words.** A case that passed in the old run and fails in the
  new one appears under `flipped` with its `case_index` and the stored `reasoning` of the
  worst-dropping dimension. A case's verdict is the conjunction over the observations that carry one,
  because a compare run writes several cells per case and "one target passed" is not the case passing.
- **Every failure family carries its denominator.** `parse_failures`, `low_agreement`,
  `injection_suspected` and `floor_hit` are counted per run as `cases` out of the `denominator` of
  cases that *could* have tripped them (a verdict with no sample accounting cannot have had a parse
  failure; a dimension with no floor cannot hit one). A family whose denominator is `0` renders
  `status: "not_measured"`, **never `0`** — a detector that cannot fire and a detector that found
  nothing call for opposite actions. `low_agreement` uses the same constant `scores_review` triages a
  single verdict with, so the family count and the review queue cannot disagree about what a shaky
  verdict is.
- **A freeform-only run says so.** Two runs with no dimensional verdicts answer
  `status: "no_dimensions"` naming the freeform contract (criteria text + threshold, one overall
  score) as the reason and naming `rubric_id` as the repair. An empty dimension array would read as
  "nothing regressed", which is the one answer this surface must never give by accident.
- **The comparability rule is called, not copied.** `benchmarks::instrument_moved` already refuses to
  subtract numbers produced by different judges or rubrics; this route calls it and returns `409`
  with that function's exact wording. A diff across a judge swap is a methodology change, not a
  regression.
- **Cases are paired by `case_index`.** Cases present on one side only are reported as
  `unpaired_before` / `unpaired_after` rather than averaged in, because averaging over two different
  populations is how a dataset edit reads as a regression.

Purely additive, and deliberately **no new `Store` method**: the arithmetic is a pure fold over two
`Vec<Score>` (`crates/api/src/benchmarks_regression/diff.rs`) above the trait, so SQLite and Postgres
cannot diverge on it — the backend-parity gap a `score_deltas_by_dimension` trait method would have
opened cannot exist here. Nothing stored changes and `GET .../gate` is byte-identical for all five of
its statuses.

## A benchmark certifies a declared use case

A benchmark may name the use case it certifies: `use_case` on `POST /v1/projects/{id}/benchmarks`,
checked against the project's registry (an unknown key is a `400` naming the declared keys; absent
stays allowed). `GET /v1/projects/{id}/use-cases/{key}/benchmarks` lists the benchmarks that cover one.
It is a registry join by convention, not a foreign key, and **an unbenchmarked use case is a finding,
never a refusal**.

`GET /v1/projects/{id}/use-cases/coverage` gains an `evidence` object on every declared row, all keys
always present:

- **`state`** is `none` (with `reason`: `no_benchmark` or `no_finished_run`), `fresh`, or `stale`. The
  evidence is the newest *finished* run (`running` and `cancelled` runs certify nothing) among the
  covering benchmarks, picked by `started_at DESC, id DESC`.
- **Shelf life.** A run older than `max_age_days` (query parameter; default
  `DEFAULT_EVIDENCE_MAX_AGE_DAYS` = 30, bounds 1-3650) reads `stale`, not as coverage. A benchmark is a
  perishable: the model behind an alias moves, the prompt drifts, the corpus ages.
- **`model_agreement`** compares the use case's `expected_models` (`[provider/]model[@effort]`) with the
  target the run's report recorded: `agrees`, `disagrees` (names both sides) or `not_comparable` (with
  the reason: no `expected_models`, a simple-mode run whose report names no generator, or an opaque HTTP
  endpoint). Effort is part of identity: an expected `opus@xhigh` is not met by `opus` at the provider
  default, whose report says `effort: null`. Model ids compare exactly; aliases are not resolved.

Both SQLite and Postgres implement `list_benchmarks_for_use_case` and `use_case_evidence`
(surface `use_cases`); Firestore does not serve the registry and answers `501`.

## Which cases still tell the targets apart (track residue, M32)

A benchmark's cases age at different rates. Some stop separating anything because every target
passes them; some never separated anything because no target does; a few are where the judge itself
is in doubt. A run's mean hides all three. `GET /v1/benchmarks/{id}/case-stats` answers per case,
from what is already stored.

**The three classes.** Over the newest `runs=N` comparable runs of **each target** (default 5,
1-50), a case is:

| class | rule | what it means |
|---|---|---|
| `separating` | some judged cells pass and some fail | it still tells targets, or runs, apart |
| `hard` | no target passed it in any folded run | nothing clears it; a ceiling, or a broken case |
| `saturated` | every target passed it in every folded run | it costs a call per target per run and separates nothing |

There is no fourth value: `class` is one of the three or `null`. `null` (counted as `unclassified`)
means at least one target has no pass/fail on that case in the folded runs, and the response names
which (`unmeasured`). "Three of four targets passed it" is not "every target passed it", and the
fold does not round the first up to the second. A case inside one target that passed in some runs
and failed in others carries `unstable: true`; it is `separating`, but what it separates is one
model from itself.

This is a computed class, not the `difficulty` a person grades a case with in §1b (`easy < medium <
hard`). The two share one word and nothing else: `difficulty` is authored and stored on the case;
the class is recomputed from runs every time it is asked for.

**Which runs are folded.** A run is folded when it finished, was scored by the judge and rubric the
benchmark uses now (the gate's own comparability rule), and recorded the same `dataset_version` and
`cases_planned` as the newest such run, wherever both recorded one. Everything else is left out and
**counted by reason** in `excluded`: `unfinished`, `pairwise` (a game has a winner, not a per-target
pass), `instrument_moved`, `dataset_version`, `case_count`. A comparison run is one stored run per
target, so `runs=5` is five comparisons, not five rows. A single-target run folds under the target
name `(benchmark)`.

A case is identified by its **1-based index** in the case list (`case`); `id` is present only when
the case carries one. Index identity holds exactly as long as the list does not move, which is what
the `dataset_version` and case-count checks protect. An edit that replaces a case and keeps the
count is invisible here, as it is to the gate.

**`judge_check`.** A class is the judge's opinion, repeated. `judge_check: true` marks a case where,
on at least one folded cell, a label on the same subject contradicts the judge's verdict: the label
and the verdict disagree on pass/fail, or the judge's normalised value is 0.25 or more away from the
label's. That is the review queue's own definition (`human_pass_mismatch`, `human_disagreement`),
applied to labels on the score or on the event it judged. `judge_check_sources` says which kind of
label did it: `human`, or `outcome:<policy>@v<n>` for a label an outcome policy derived
(`docs/OUTCOMES.md`). By default both kinds can raise the flag; `label_source=human` or
`label_source=outcome:<policy>[@v<n>]` narrows it. `label_source` never changes a class, only the
flag. `threshold` is the pass bar for a label that carries no explicit pass/fail. When a project
holds more labels than one request reads, the response carries `labels_truncated: true` rather than
reporting an incomplete check as a complete one.

Read key. CLI: `lt benchmarks case-stats <id> [--runs N] [--label-source human]`. MCP read tool:
`get_benchmark_case_stats`. No `Store` method was added: the classes are a pure fold
(`lighttrack_core::case_stats::fold`) above the trait, so two backends cannot disagree on them. A
backend that does not serve labels answers `501` rather than `judge_check: false` everywhere.

### `lt-runner spec propose`: the retire half

```
lt-runner spec propose --benchmark <id> --from stats [--runs 5] [--out evals/<name>.proposal.json] [--md review.md]
```

writes a proposal file and changes nothing else: not the benchmark, not a spec. The format is
**`lighttrack-spec-proposal/1`** (the name the eval-file noun `spec` gives it; there is no
`suite-proposal` format):

```json
{
  "schema": "lighttrack-spec-proposal/1",
  "benchmark": { "id": "…", "name": "issue-triage" },
  "generated_at": "2026-12-14T09:00:00.000000000Z",
  "runs": [ { "id": "…", "target": "claude/opus@low", "status": "passed" } ],
  "stats": { "runs_requested": 5, "label_source": "any", "targets": ["…"], "cases": 36,
             "counts": { "separating": 13, "hard": 1, "saturated": 22, "unclassified": 0, "judge_check": 19 } },
  "add": [],
  "retire": [ { "case": 4, "class": "saturated", "reason": "saturated",
                "evidence": [ { "target": "claude/opus@low", "runs": 1, "passes": 1 } ] } ],
  "keep":   [ { "case": 9, "class": "saturated", "reason": "judge_check",
                "sources": ["outcome:github-labels@v1"], "detail": "…" } ]
}
```

- **`retire`** is every `saturated` case with no `judge_check`.
- **`keep`** is every `saturated` case **with** `judge_check`, and says why. A case every target
  passes while a label says the judge was wrong about it is evidence about the judge; retiring it
  on the judge's word would delete the evidence. `separating`, `hard` and unclassified cases are in
  neither list: nothing is proposed about them.
- **`add`** is mined from what the project recorded (next section). It is empty, and the file has
  no `evidence` block, when `--from stats` is the only source asked for.
- With no finished comparable run and `--from stats` alone, the command fails and writes nothing:
  an empty proposal would read as "nothing to retire", which no run supports. With other sources
  asked for it prints that nothing was folded and still mines them.

On the Lab #1 recording (36 issues, four targets, one comparison, `cases/issue-triage/lab1/`) the judge
calls 22 cases saturated; outcome labels contradict it on 8 of them, so the proposal retires 14 and
keeps 8. Scored against the maintainers' triage instead of the judge, the same recording is 17
separating, 4 hard and 15 saturated, of which one carries a judge check. Both readings are pinned
by tests (`crates/api/src/tests_case_stats.rs`, `crates/core/src/case_stats/lab_tests.rs`).

### Mined cases: `spec propose`, `spec apply`, `spec explain`

```
lt-runner spec propose --benchmark <id> | --spec <file> [--runs 5]
                       [--from stats,outcomes,replays,regression] [--threshold <0..1>]
                       [--out evals/<name>.proposal.json] [--md review.md]
lt-runner spec apply <proposal.json> --spec <file> [--inline]
lt-runner spec explain <case> --benchmark <id> [--runs 5] [--proposal <file>]
```

`--spec <file>` names the benchmark by the spec it was upserted from (the newest benchmark of that
name in the spec's project); it does not create one. `--from` defaults to all four sources and an
unknown one is refused by name.

**What `add` is mined from.** Three signals, each a reading of rows that already exist:

| `mined.signal` | An input is proposed when | Proof |
|---|---|---|
| `judge_vs_outcome` | a served answer got a pass from the judge and a fail from a derived outcome label (`outcomes`, newest version of each policy) | yes, when the policy compares against a reference; `null` for a pass/fail-only policy |
| `replay_lost` | a recorded replay lists the event under `flips.lost` (`replays`; A/A replays and pending ones are skipped) | `null` |
| `regression` | the event is in the benchmark's `regression_dataset` (`regression`) | `null` |

The verdicts an outcome is compared with are the ones stored under the policy's `rubric_id` (the
benchmark's own when the policy names none): the judge production was watched by, which is not
necessarily the benchmark's. The judge's value is cut at `--threshold`, which defaults to that
rubric's own threshold; the comparison is on the policy's `dimension` when it names one.
An input the benchmark already has a case for — by case `id` or by source event — is not proposed
again (`evidence.skipped.already_in_benchmark`). The reverse disagreement — the
judge failed an answer the outcome accepted — is **reported and not proposed**
(`evidence.withheld`). That answer passes the case its input would make, so the case would have
been green on the day it was mined; it is evidence about the judge, and the place to act on it is
the judge's calibration.

**One entry per distinct input.** Four answers to one input are one case. Rows are folded by input
fingerprint (the function a dataset item's `input_hash` is: case-folded, whitespace-collapsed
sha256), and the file counts both: `evidence.add = { rows, inputs }`, and the same per signal.

```json
"add": [ {
  "id": "mined-0df4081af0cd",
  "source": { "event": "lab-144060-claude-haiku-low", "sha256": "8d1a2f16…" },
  "also": ["lab-144060-claude-opus-low", "lab-144060-claude-sonnet-low"],
  "rows": 3,
  "expected": { "kind": "failing-test", "sigs": ["api-machinery"] },
  "tier": "separating",
  "mined": { "signal": "judge_vs_outcome", "at": "2026-12-14T09:00:00.000000000Z",
             "policy": "github-labels@v1", "dimension": "triage_correct" },
  "proof": { "policy": "github-labels@v1", "served": "fail", "reference": "pass", "served_answers": 3 }
} ],
"evidence": { "sources": ["stats","outcomes","replays","regression"],
              "add": { "rows": 21, "inputs": 11 },
              "signals": { "judge_vs_outcome": { "rows": 21, "inputs": 11 } },
              "withheld": [ { "event": "…", "also": ["…"], "reason": "served_answer_passes_reference" } ] }
```

- **Ids and hashes only.** An entry names a recorded event and the sha256 of its input. The file
  never holds an input or an answer: it is written into a repository, and the traffic it was mined
  from is not the repository's to publish. `id` is `mined-` plus twelve hex digits of the input
  fingerprint, so mining the same input twice proposes the same id.
- **`proof`** says the answer that was served **fails** the case and the reference passes it. Both
  are computed with the policy's own comparator (`lighttrack_core::score_against_reference`, the
  function a derived label and an outcome-scored replay use). A case the broken answer already
  passes proves nothing, so an input none of whose served answers fails the reference is left out
  (`evidence.skipped.served_answer_passes_reference`), and so is one whose reference cannot satisfy
  its own comparators (`reference_unsatisfiable`). `served` is therefore always `fail` and
  `reference` always `pass`; `served_answers` is how many answers were checked and failed. A
  judge-only signal has `proof: null`: nothing but a judge says the served answer was wrong.
- **`expected`** is the reference the outcome carried, copied only when it is label-shaped — every
  string in it at most 64 characters on one line, at most 512 bytes in all. A longer reference is
  text somebody wrote, so the entry carries `expected: null` and `expected_sha256` instead and the
  count is in `evidence.skipped.expected_withheld`.
- **`tier`** is what the input measured across every served answer to it that has an outcome label:
  `hard` (none passed), `separating` (some did), `saturated`. Absent when no outcome label exists,
  and on every entry when the project has more than 2,000 outcome-labelled answers (classing an
  input reads each one's event; the file says so under `evidence.notes`).
  It is exactly `separating | hard | saturated`; a proposal never writes `holdout`.
- Entries are ordered by signal (proofs first), then by the dimension the outcome contradicted,
  then by id. There is no clustering.

On the Lab #1 recording the judge passed 21 answers the maintainers' triage failed. They are 11
distinct issues, so `add` has 11 entries — 4 `hard`, 7 `separating`, every one with `proof.served
== "fail"` — and one issue is withheld because the judge failed two answers the triage accepted.
The test plants a sentinel in every event's input and answer and scans the file and its Markdown
for it (`crates/runner/src/mine/tests_lab.rs`). That test runs the real command against a stub
server loaded from the recording; the labels are built by core's `derived_label`, not by the API's
derive route.

**Case keys.** A spec case accepts, beside `input` and `expected`:

| Key | Meaning |
|---|---|
| `id` | A non-empty name, unique within the spec. Run reports carry it as `cases[].id` (`failing_cases[].id` in rubric mode), and case statistics as `cases[].id`. |
| `source: { event, sha256 }` | The recorded event the input is. With no `input`, the input is fetched when the spec runs (below) and `sha256` is required. |
| `tier` | `separating`, `hard` or `saturated`. Any other value is refused. |
| `mined: { signal, at }` | Provenance. Checked, never stored, and not part of the digest. |
| `ref` | The git ref a task's workspace starts at: a branch, tag or sha (a value git would read as an option or a range is refused). Read by an `agent` target ([HARNESS_BENCH.md](HARNESS_BENCH.md)); absent means `HEAD`. Other target kinds ignore it. |
| `env` | Literal `NAME: value` pairs added to this case's `exec` checks, on top of the rubric's `check.env` (the case wins a clash), so one rubric command can dispatch on which case it is checking. Applied in compare mode (a benchmark with targets), for every target kind; a benchmark that judges outputs already stored on its cases does not apply it. A name that is not a variable name, or that looks like a credential (the `check.env` rule, §3d), is refused — in the spec, at `POST /v1/projects/:id/benchmarks`, and when the sandbox job is built. Never read from the host environment. |

A case with only `input` and `expected` is the case it always was: the added fields are absent
from the wire when unset, and the digest of `examples/eval-gate/lighttrack.yml` is pinned to the
value it had before these keys existed (`crates/runner/src/spec/tests_cases.rs`). An unknown case
key is still refused by name.

**Event-sourced cases.** `spec apply` writes an added case as `id`, `expected`, `source`, `tier`
and `mined`, with no `input`. When `bench --spec` runs, each such case's input is fetched with
`GET /v1/events/{id}` from the server the run talks to, immediately before the benchmark is
upserted, and hashed. The input is the event's stored input when that is a string, its single user
turn when it is chat-shaped, and otherwise the stored value as JSON text. A case whose event is
missing, has no input, or does not hash to `source.sha256` **does not run and is not hidden**: it
is dropped from that run's case list, the run report carries `unresolved: <n>` and `partial: true`,
the run's status is `partial`, the gate report carries `unresolved` and names each case in
`caveats`, and `--gate` exits 4. A `--baseline` is not seeded into such a run. If no case can be
resolved nothing is run or recorded and `--gate` exits 4 (without `--gate`, 1).

So **a mined spec in the default CI Action is unverified, by construction**: the Action starts an
empty server, which holds none of the events. A mined spec is verified against the server that
recorded the traffic, or with `--inline`. The spec digest is computed from the file — the event id
and hash, not the fetched text — so it is the same on both servers.

`spec apply --inline` fetches each added case's input, checks it against the proposal's hash, runs
it through `lighttrack_anon::scrub`, and writes the scrubbed text as `input`; `source.sha256` then
records the original input's hash and is not checked again. Use it only in a repository that may
hold the text. A withheld `expected` is not fetched by either form.

**What `apply` edits.** Only the spec's case list, in the place the spec keeps it: a `cases_file`
that is JSONL keeps every surviving line byte for byte and gains one line per added case; a JSON
array file is rewritten; inline `cases:` has that one top-level block re-emitted (comments inside
it are lost, everything outside it is kept). A retire entry with an `id` removes the case with
that id. One without removes by position, and only while the spec has as many cases as the
proposal was folded over; otherwise it is skipped and says so. A case that carries a `holdout` key
is never removed, and no key `apply` does not write is changed. Applying twice adds nothing twice.
Nothing is written to the server.

**Applying a proposal orphans the baseline.** The edited spec measures something else, so its
digest changes, the upsert creates a new benchmark, and a baseline file written for the old case
list is refused as "recorded for a different spec": the next gated run exits 4 until a new
baseline is written on a trusted run. This is the rule that stops a retired case turning a red
gate green, and it is pinned by a test (`crates/runner/src/mine/tests_apply.rs`). Pairing by case
`id` across an edit is not built. A replay's benchmark is a separate benchmark and never seeds an
authored spec's history.

`spec explain <case>` takes a case `id` or a 1-based position and prints its class over the folded
runs, each target's passes, whether a label contradicts the judge on it, and — from the proposal
file, since a benchmark stores what a case is and not the argument for adding it — the signal that
mined it and its proof. Without `--proposal` it reads `evals/<benchmark name>.proposal.json` when
that file exists.

### Is a case a fair question? `lt-runner spec fairness` (M34)

```
lt-runner spec fairness --spec F --target LABEL --reference LABEL [--trials 8] [--target-band 1-5]
                        [--reference-min 6] [--case ID]... [--report out.json] [--plan]
lt-runner spec fairness --from-trials trials.jsonl [--trials N --target-band A-B --reference-min K]
```

`case-stats` says which cases separate nothing; it cannot say why. A case no target passes may be too
hard, or its expected answer may be wrong. This command asks a second, stronger model: each case is
run `--trials` times on the **target** (the model the benchmark is for) and on the **reference**,
both named by their label in the spec, and graded with the spec's rubric.

| verdict | rule, at the defaults | read it as |
|---|---|---|
| `fair` | reference at least 6 of 8, target 1-5 of 8 | answerable, and the target has room to improve |
| `too_easy` | reference at least 6, target 6 or more | little left to learn from it |
| `out_of_reach` | reference at least 6, target below the band (0) | answerable, not by the target |
| `suspect` | reference below 6 | broken, or beyond both models: **the counts cannot say which** |
| `unmeasured` | a side finished fewer than 8 trials | no verdict; a crashed trial is never a failure |

The bands are counts out of `--trials`, so changing one means restating the other two. A band that
does not fit is refused by name before anything runs: a target band that starts at 0, or whose upper
end is not below the trial count, or a reference minimum above it.

**Small counts are unstable**, and the report says so under every table. Each side carries its count
and the exact (Clopper-Pearson) 95% interval on its pass rate: 3 of 8 is 9-76%. `flip_chance`
(`rerun differs` in the text) is the chance that the same trials run once more would give another
verdict, computed from the counts with a uniform prior on each pass rate. A verdict is a reason to open the
case and read it.

**What a live run does.** The draws are *not* pinned to temperature 0, as a one-sample `bench` run's
are: eight pinned answers are one answer counted eight times. Generation, grading and
event-sourced cases (`source.event`) otherwise work as in `bench --spec`; nothing is posted to the
server. Held-out cases are included, so do not hand the report to an agent that is tuning on the
rest. The run prints its estimate first and refuses to start when that is over `--max-cost`; the same
ceiling then stops it between trials, and whole cases are finished in order rather than a little of
each. Once a trial crashes, its case is already `unmeasured` and its other trials are not paid for. A
refused model or a spent seat ends the run. Two things are warned about in the text and the report: a
reference that is the same model as the target, and a judge from the same family as either side.
`--plan` prints the calls and the estimate and makes none.

**`--from-trials`** reads trials run elsewhere, one `{"case": "...", "side": "target"|"reference",
"pass": true|false}` per line, and makes no network or model call; the same file gives the same
report. Leave a crashed trial out of the file. An unknown key is refused, because a row saying both
`"pass": false` and `"error"` is a crash that would be counted as a failure. More trials on a side
than `--trials` is refused too: 5 of 20 is not 5 of 8.

**Exit codes.** `0`: the report was written and every case has a verdict (of any kind; an unfair case
is a finding, not a failure). `4`: the report was written with `status: "partial"`, because at least
one case is `unmeasured`: the ceiling was reached, a trial crashed, an event could not be fetched, or
the file holds too few trials. `1`: no report, because the band, spec or file was refused or the
estimate is over `--max-cost`. `2`: the command line itself was wrong.

It reports only. It never edits the spec, drops a case or writes a `difficulty` (§1b): that grade is
used to explain pass rates, and one derived from pass rates would be circular.

### Targeted re-run: `bench --cases` (track residue, M32)

```
lt-runner bench --benchmark <id> --cases 3,7[,<case id>] [--gate] [--report <file>]
```

Runs the named cases and nothing else, in simple, rubric and compare mode. A selector is a 1-based
index into the benchmark's case list (inline cases first, then the referenced dataset's items) or a
case `id`; duplicates collapse, order does not matter, and an index past the end or an id no case
carries fails before any paid call. The cost pre-flight and the live `--max-cost` ceiling cover
only the named cases.

What the run records: status `partial`; on the report `cases_run` (ascending indexes), `partial:
true`, `partial_reason: "cases"`; in compare mode `unselected_cases` beside the existing
`skipped_cases`, and `budget_halted: false` unless the money did run out. `cases_planned` stays the
size of the whole list and every logged case keeps its own index, so a per-case reader
(`case-stats`, the regression diff) lines a targeted run up with whole runs case by case.

What it can never be: a gate verdict (`--gate` exits 4), a baseline (`--write-baseline` is refused;
the paired test, the baseline seed, the gate endpoint and the regression diff's default all skip
it), or a pairwise tournament. The paired figures a compare-mode targeted run prints are computed
over the cases it shares with the previous whole run, which is at most the cases named, and the
output says "subset". See [CI_GATE.md](CI_GATE.md), "Targeted re-runs".

A queued run takes the same list as `cases: [3, 7]` on `POST /v1/benchmarks/:id/enqueue` (indexes
only, because the door validates them before a worker sees the case list). Rubric mode judges a
targeted run case by case even when a batch size was asked for.
