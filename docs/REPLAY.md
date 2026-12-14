# Replay — recorded traffic, re-answered by a candidate

A benchmark answers "how good is this configuration on the cases I wrote". The question that comes
up more often is narrower: *production answered these requests last week with one model; what would
have changed if it had been another?* The requests already exist, with the answers that were
actually served. A **replay** asks a candidate the same requests and scores both sets of answers the
same way.

```
lt-runner --model <judge> replay --project <p> --since 7d [--until <ts>] [--name <use-case-or-route>]
    [--served <provider/model>] --candidate <provider/model[@effort]> [--system-prompt-file <f>]
    [--n 100] [--strategy recent|random|stratified] [--score-by auto|outcome|judge]
    [--policy <name>] [--rubric <id>] [--aa] [--gate]
    [--report <f>] [--report-md <f>] [--no-store-answers]
```

`--since` and `--until` take `7d`, `36h`, `90m` (back from now) or an RFC3339 timestamp. The global
`--model` is the judge and the global `--max-cost` (default $25, `0` for none) is the ceiling on
what the candidate arm may spend. `--candidate` may also be an `http(s)` URL that answers like an
[`http` target](BENCHMARK_FRAMEWORK.md); it is required unless `--aa`.

## Two arms over one pinned cohort

- **Served arm.** The output stored on each sampled event. Nothing is generated: the report's
  `served.calls` is `0`, and the run records its target with `target_kind: {"type":"served"}`.
- **Candidate arm.** One engine call per sampled input, made **directly** through the engine and
  never through `lt-gateway` (which would apply the application's admission policy and record the
  call as the application's traffic). Each request is replayed under **its own** system prompt,
  unless `--system-prompt-file` puts one prompt over all of them — then `candidate.
  system_prompt_sha256` is that prompt's hash, and is `null` otherwise.

Inputs are read from the events themselves, not from a dataset built out of them: dataset import
flattens the input to one string and drops the system prompt and the message structure.

The sampled event ids, sorted, are the **manifest**; `manifest_sha256` is the hash of that list.
Case `k` of either run is the `k`-th id. The cohort is a set — the order events were fetched or
scored in changes nothing, and adding, dropping or replacing one event changes the hash. Two
replays are comparable when their hashes match.

`--strategy` decides the draw when more than `--n` events are eligible: `recent` takes the newest,
`random` orders by a hash of the event id (uniform over ids, and the same draw every time, so a
replay can be re-run), `stratified` deals round-robin across the served `provider/model`s so a
target that served 2% of the window is not sampled away.

## What can be replayed

An event is eligible when all of these hold. The rest are **counted under the first reason that
refused them**, in `window.ineligible`, so `eligible / of` is never a bare ratio.

| Key in `window.ineligible` | The event was refused because |
|---|---|
| `status_not_success` | the request errored or timed out |
| `redaction_hash`, `redaction_drop` | the project stores a hash of payloads, or none |
| `no_redaction_stamp` | the row predates redaction stamping, so what was stored is unknown |
| `no_input`, `no_output` | no content was recorded (`LIGHTTRACK_GATEWAY_OMIT_CONTENT`, or an SDK that sent none) |
| `tools` | the request offered or called tools (`metadata.gateway.tools`, or `tool_calls` on the output) |
| `multi_turn` | more than one user turn, or any assistant turn |
| `unsupported_input`, `unsupported_output` | the stored content is not text this build can replay (an image part, a non-text output object) |

A replay with **nothing eligible fails** (exit 1) and names the commonest reason in words — for
example `no replayable events: 0 eligible of 412 in the window — project redaction is hash (412)`.
It never reports an empty pass. Nothing is registered, generated or recorded in that case.

`window.scrubbed` counts sampled events whose stored text the ingest scrub rewrote. The candidate
saw the scrubbed input, not the one production saw; the count is the disclosure, and it cannot be
undone.

## Scoring

`scored_by` names the scorer whose verdict the replay carries. There are two, and `--score-by auto`
(the default) takes the first that applies:

1. **`outcome_reference`** — both arms compared with what an outcome recorded as the right answer.
2. **`judge`** — the rubric judge scores both arms (`--rubric <id>`).

`--score-by outcome` and `--score-by judge` name one. A scorer asked for by name is that scorer or
an error saying what it lacks; it never falls through to the other. Which scorers can read the
cohort is settled **before the candidate is asked anything**: a replay nothing can score exits 1
without spending on generation and without registering.

### By outcome reference

An outcome is what someone did with an answer after it was served ([OUTCOMES.md](OUTCOMES.md)). When
the project has an outcome policy with a **reference** signal — the maintainers' labels, the reply
that was actually sent — the reference is the right answer as the world recorded it, and any answer
can be held against it with the policy's comparators. So:

- the **served** answer's verdict is the policy's derivation over the event's outcomes (the same
  `derive` the label door uses, on the same settle window and precedence);
- the **candidate's** answer is compared with the **same reference** by the same function
  (`score_against_reference`). A candidate answer byte-identical to the served one takes the served
  verdict outright.

No judge is called, `judge` is `null`, and `policy` names the rule as `<name>@v<n>`. Scores are `1`
or `0`. Outcomes reported against a trace count for an event only when it is the trace's single
successful call — the rule the derive door applies.

**An outcome does not transfer to a different answer.** A thumbs-up, an edit or a revert is about
the answer it was given for. A deciding outcome with no reference therefore scores the served arm
only; the candidate has a verdict on that request only if it said exactly the same thing, and the
request is otherwise `void`. For the same reason a policy with no reference signal cannot score a
replay at all: `--policy <name>` naming one is an error, not a quiet switch to the judge.

**Coverage.** A request is *covered* when its outcomes settle with a reference: not pending inside
`settle_secs`, not unread, not unusable. `auto` takes the outcome reference only when **every**
sampled request is covered — a verdict over the part of the traffic someone happened to act on is a
different cohort from the one that was drawn. With partial coverage `auto` uses the judge if
`--rubric` was given and otherwise stops, naming the count (`settles 30 of the 36 sampled
requests`). `--score-by outcome` scores the covered requests and counts the rest as `void`; with
none covered it is exit 1.

**Which policy.** `--policy <name>` names it (newest version). Without it the project's single
policy carrying a reference is used; with none, or with several, outcome scoring is not available
and stderr says why.

The served text is compared as the candidate's is: the stored output's text, parsed as JSON when
it is JSON (bare or in one code fence).

### By judge

The rubric judge scores both arms on the request's user turn and each arm's answer. It is called as
little as the evidence allows:

- A served answer this judge already scored under this rubric keeps that verdict
  (`judge.reused`). A stored verdict counts as "this judge's" when its `scored_by` is the judge spec
  the replay runs with — `provider/model`, or the bare model a provider reports back. Only the
  newest 1,000 verdicts under the rubric are read; an older one is not found and the event is judged
  again, which costs a call and cannot produce a wrong answer.
- A candidate answer **byte-identical** to the served one (sha256) takes the served verdict with no
  call (`judge.identical`). Same text, same verdict.
- Everything else is scored during the replay (`judge.calls`): a judge call when the rubric has a
  model-judged dimension, a local check when every dimension is deterministic.

`judge.trust` is the judge's standing on this rubric, verbatim from `GET /v1/judges/trust`
(`trusted`, `untrusted`, `unknown`), with `judge.label_source` naming the labels it was measured
against. A rubric no model judges reports `not_applicable`; an unreadable answer is `null`. A replay
scored by an untrusted judge is still recorded — the report says who scored it so the reader can
decide.

### Both, side by side

A judge-scored replay shows only the regressions the judge can see. When both scorers can read the
cohort — a reference policy covers at least one sampled request **and** `--rubric` was given — both
run. One is the verdict (`scored_by`, by the rules above); the other is carried in `also`:

```
also { scored_by, policy, judge, paired, transitions, lost[], gained[], status }
```

`also.lost` and `also.gained` are event ids, one per distinct input, as in `flips`. `also.status` is
what that reading alone would have concluded. It is printed and never acted on: `status`, the
gate's exit code and the judge trust the gate reads are the verdict's. The Markdown view lists the
requests only one of the two readings lost — an answer the judge passes on both sides and the
outcomes mark wrong on one is exactly what the second column is for. Only the verdict's scorer
writes scores.

## The report

`GET /v1/replays/{id}` (and `--report`, which writes the same body) carries the run fields beside
the `replay` block:

```
replay {
  arm, pair_run,
  window   { since, until, name, sampled, eligible, of, ineligible{}, scrubbed, strategy },
  manifest_sha256, manifest[],
  served   { targets{ "provider/model": n }, calls },
  candidate{ target, calls, system_prompt_sha256, cost_usd },
  scored_by, policy,
  judge    { model, rubric_id, trust, label_source, calls, reused, identical },
  paired   { n, delta, z, p, mcnemar_p, source },
  transitions { stable_pass, stable_fail, lost, gained, void },
  flips    { lost[], gained[] },
  aa_floor { run_id, disagreement, n }, aa,
  also     { scored_by, policy, judge, paired, transitions, lost[], gained[], status },
  status, claim
}
```

- **`paired`** is the existing paired test (`docs/BENCHMARK_FRAMEWORK.md`) over the events both arms
  have a verdict for: `delta` is the mean of *candidate − served*, so a negative delta is the
  candidate doing worse. `z` is `null` when every pair moved by the same non-zero amount (no spread
  to divide by; `p` is then 0). The whole object is `null` when fewer than two events are paired.
  `source` is `outcome` when the per-request scores are anchored to outcomes, and absent on a
  judge-scored replay.
- **`paired.mcnemar_p`** is the exact two-sided McNemar p on the pass/fail flips: with `b` requests
  lost and `c` gained, `2·P(X ≤ min(b, c))` for `X ~ Binomial(b + c, ½)`, capped at 1. Exact, not the
  χ² approximation, because flip counts are small. It reads only which side of the bar each answer
  landed on and is printed beside the z; it does not decide `status`.
- **`status`** uses the run vocabulary unchanged: `regressed` when the delta is negative and
  significant at α = 0.05, `passed` when a pairing exists and it is not, `no_baseline` when there is
  no pairing to test, and `partial` when the cost ceiling stopped the candidate arm (below).
  `passed` means "no significant drop on this cohort", not "equivalent": no non-inferiority margin
  is applied.
- **`transitions`** are gross counts, one per sampled event: 5 lost and 5 gained is not "no change".
  `void` is an event where an arm has no verdict (the candidate errored, or the judge returned
  none); it is counted and belongs to neither side.
- **`flips`** list each request whose pass/fail changed, by event id, with both scores and — unless
  `--no-store-answers` — both answers (capped at 8,192 characters). They are listed once per
  distinct input: when production served the same input more than once and each copy flipped the
  same way, the other event ids are in `also`. The transition counts stay per event.
- **`claim`** is printed on every report: the delta is a fixed-set difference over the pinned cohort
  of recorded requests. It says how those answers would have changed. It is not an estimate for
  traffic that has not happened.
- **`policy` and `aa_floor` are `null` when they do not apply** — a judge-scored replay has no
  policy, and a floor nobody measured is not a floor of zero. The Markdown view prints "not
  measured".

The command prints the Markdown view (`lt replays show <id>` prints the same one) and, without
`--gate`, exits 0 once the replay is recorded, whatever its status.

## The A/A floor

A configuration disagrees with itself: sampling, a provider's drift, a judge's variance. Before a
delta between two configurations means anything, that noise has to be measured on the same traffic.

```
lt-runner replay --project <p> --since 7d --name <use-case> --aa [--candidate <provider/model@effort>]
```

`--aa` replays **the served configuration against itself**. The candidate is the window's single
served `provider/model`; if the window was served by several, narrow it with `--served`. Events do
not record the effort a request was served with, so name it with `--candidate claude/opus@low` when
it matters — the model must still be the one that served the window, or the command refuses. Each
request keeps its own system prompt (`--system-prompt-file` is refused with `--aa`).

The A/A replay's report has `aa: true` and its own `aa_floor`:
`{ run_id: <this replay>, disagreement: (lost + gained) / n, n }` over the requests with a verdict
on both arms. Every **later** replay of the same name whose sampled requests were served by the
same set of `provider/model`s, scored by the same scorer, carries the newest such floor with the A/A
run's id. A floor measured under the judge is not borrowed by an outcome-scored replay, or the
other way round: they are different quantities.

When no A/A replay exists, `aa_floor` is `null` and the report says "not measured". It is never 0.
The floor is printed beside the delta; it does not change `status`. A delta of a few flips against
a floor of the same size is not evidence of a difference, and that judgement is the reader's.

## `--gate`

`lt-runner replay --gate` exits by the verdict, on the contract `lt-runner bench --gate` uses
([CI_GATE.md](CI_GATE.md)):

| exit | status |
|---|---|
| `0` | `passed` |
| `3` | `regressed` |
| `4` | `no_baseline`, `partial`, anything else — unverified |
| `1` | the replay could not run (nothing eligible, no scorer applies, an API error) |

A **judge-scored** `regressed` exits 3 only when the judge is `trusted` for the rubric; from an
`untrusted`, `unknown` or unreadable judge it is unverified (4) with the reason printed, and a
`passed` carries a `caveat:` line. An **outcome-scored** verdict has no judge to distrust — its
trust is `not_applicable` — so `regressed` is exit 3 as stated. The `also` reading never reaches the
gate.

## Cost, and what bounds a replay

The served arm costs nothing. The candidate arm is at most one generation call per sampled request,
so `--n` bounds the number of calls. `--max-cost` bounds their dollars: the ceiling is checked
before each call, a request it stops is not asked (`void`), and the replay is recorded `partial` —
exit 4 under `--gate`, never a pass over the requests that happened to fit. Because the check is
before the call and `--jobs` calls run at once, the arm can overshoot by the calls already in
flight.

Two things the ceiling does **not** bound, said plainly:

- **The judge.** Judging is unbudgeted by design. A judge-scored replay makes at most `2 × n`
  judge calls (fewer with reuse and identical answers); `--rubric` beside an outcome-scored replay
  adds the same.
- **An unpriced candidate.** Spend is the provider-reported cost, or tokens priced from the price
  book. An `http` target that reports no cost, or a model missing from the book, spends `$0` as far
  as the ceiling can tell: `n` is then the only bound.

## What a replay writes

Three doors and nothing else: `POST /v1/replays`, `POST /v1/scores`, `POST /v1/benchmark-runs`.

- **No event is written.** A candidate's answer exists only on its score (`detail.candidate`), and
  that score carries **no `event_id`** — so traffic counts, limits and outcome pairing cannot see a
  replay. The end-to-end test asserts the event store holds exactly what it held before.
- A served verdict the judge gave during the replay is a verdict on a real event, so it is recorded
  against that event (`kind: rubric`); the next replay of the same traffic reuses it. A reused
  verdict is not written a second time.
- A served verdict that came from an **outcome** is not written. What someone did with an answer is
  ground truth, and it enters the ledger as a label through the derive door, never as a score from
  a replay. The candidate's reference verdicts are written like any candidate verdict (`kind:
  compare_cell`, no `event_id`) with `scored_by: outcome:<policy>@v<n>` and no `rubric_id`.
- The replay is stored as **two benchmark runs** under one benchmark per `(project, name)` — `name`
  is `--name`, or `all`. The benchmark's `target` is `{"replay": {"name": …}}`. `replay` is a
  reserved `target` key: `POST /v1/projects/:id/benchmarks` refuses it, and `POST /v1/replays` is
  its only writer. The served arm's run is recorded first with status `completed` (it is the
  reference, not a thing under test); the candidate arm's run carries the replay's status. Both
  carry the block, with `arm` and `pair_run` saying which is which. There is no new table, and the
  viewer's runs and diff pages show a replay like any other pair of runs.
- A replay benchmark is separate from any authored benchmark and never seeds one's baseline. A
  `served` target is refused in a stored comparison matrix (400): nothing could generate from it.

## Keys

| Call | Access |
|---|---|
| `POST /v1/replays` | `operate` (or admin). Not a ground-truth route. |
| `GET /v1/replays`, `GET /v1/replays/{id}` | `read` |
| `POST /v1/benchmark-runs` | `manage` (or admin), as before |
| `POST /v1/scores` | `ingest` (or admin), as before; a ground-truth route |

`POST /v1/replays` takes `{ project_id?, name, candidate, rubric_id?, judge_model?, mode? }` and
answers `{ replay_id, served_run_id, benchmark_id, project_id, name, mode }`. In **`caller`** mode
(the default, and what `lt-runner replay` sends) the server finds or creates the replay benchmark
and mints the two run ids; the caller runs both arms and records them. `POST /v1/benchmark-runs`
accepts a caller-chosen run id, so the replay's id — its candidate-arm run id — is known before the
first request is replayed (`D-residue-5` in [DECISIONS.md](DECISIONS.md)).

`lt-runner replay` therefore needs the **admin key**. Registering needs `operate`, recording the
verdicts needs `ingest` and recording the runs needs `manage`, and `operate` combines only with
`read` — no project key holds all three. That is the same position `lt-runner bench` is in, and it
is deliberate: an `operate` key can start a replay and read one, and cannot record a verdict or a
run, so an agent cannot hand itself a result.

Read verbs: `lt replays list [--project p] [--name n] [--limit 50]`, `lt replays show <id>
[--project p]`; MCP read tools `list_replays` and `get_replay`. With the admin key the reads need
`project`.

## Queue mode: a replay an agent starts

`POST /v1/replays` with **`mode: "queue"`** registers the replay the same way and also enqueues a
`replay_run` job; `lt-runner serve` runs both arms with its own key and records them under the ids
the response promised. The body is `lt-runner replay`'s flags as data:

```json
{ "name": "issue-triage", "candidate": "claude/sonnet@low", "mode": "queue",
  "since": "7d", "until": null, "served": null, "n": 100, "strategy": "recent",
  "score_by": "auto", "policy": null, "rubric_id": null, "system_prompt": null,
  "aa": false, "store_answers": true, "max_cost_usd": 2.50 }
```

`since` is required; `name: "all"` is the unfiltered window; `candidate` is required unless `aa`.
The answer adds `job` (the enqueued Job) to the registration. The MCP write tool **`start_replay`**
is this call with the mode fixed to `queue`; it is listed under
`LIGHTTRACK_MCP_ALLOW_WRITES=operate`.

The MCP prompt `replay-my-change` (`/lighttrack:replay-my-change`) is this journey as instructions
to an agent: agree a spend ceiling, call `start_replay`, poll `get_replay` rather than the job
queue, and read `aa_floor` before calling any flip a change. It is the one shipped prompt that asks
for a write, so it also says what to do when `start_replay` is not in the tool list: stop, and hand
the operator the `lt-runner replay` line.

`GET /v1/replays/{id}` answers for that id from the moment it is promised. Until a worker has
recorded the run it returns `{ id, project_id, name, status, pending: true, job: { id, status,
progress, error }, replay: null }` — `status` is then the **job's** (`queued`, `running`, `failed`,
…), not a verdict — and the full report afterwards. This matters because the job queue itself
(`GET /v1/jobs`) is admin-only: the key that started a replay follows it here. A finished job's
`result` carries `replay_id`, `status`, `scored_by` and `gate_exit_code` (what `--gate` would have
exited with) for whoever does read the queue.

A `replay_run` job may also be enqueued through `POST /v1/jobs` or a schedule (admin). Without a
registration in its payload the worker registers the replay itself.

**What bounds a replay an operate key starts** (`D-residue-6`):

| Bound | Rule |
|---|---|
| Calls | `n` ≤ 1000 (default 100): at most one candidate call per sampled request. 400 above it. |
| Dollars | A project key **must** send `max_cost_usd` (400 without it, 400 when not positive). The worker runs the candidate arm under `min(--max-cost, max_cost_usd)`; reaching it records the replay `partial`. An operator may omit it — the worker's own `--max-cost` still applies. |
| Where requests go | A project key may queue only a `provider/model[@effort]` candidate. An `http(s)` URL is 400: the worker would send the project's recorded requests to it. The admin key may queue one. |

Not bounded, as above: judge calls (at most `2 × n` per judge-scored reading), the spend of a
candidate the price book cannot price, and — as for benchmark runs — the **number** of replays a
key starts. Revoking the key is the control for the last.

## What a replay cannot tell you

- **A judge-scored replay is the judge's view.** Both arms are scored by one judge under one rubric.
  A judge that prefers its own family's phrasing moves the delta. Read `judge.trust` first, and
  `also` when the traffic carries outcomes.
- **An outcome-scored replay is the comparator's view.** "Right" means "matches the reference under
  the policy's comparators". An answer that is better than what the maintainers did scores 0, and
  the requests somebody acted on are not a random sample of the traffic.
- **Engine defaults.** Events do not record the sampling parameters (temperature, max tokens) a
  request was served with. The candidate runs at the engine's defaults, pinned for repeatability
  where the provider allows it.
- **One configuration disagrees with itself.** Until an A/A replay measures how often (`--aa`), a
  small number of flips in either direction is not evidence of a difference. The floor is printed,
  not applied: no margin is subtracted from the delta.
- **Single-turn text only.** Tool-calling and multi-turn requests are refused by name and counted;
  if they are most of a use case's traffic, `eligible / of` says so before the delta does.
