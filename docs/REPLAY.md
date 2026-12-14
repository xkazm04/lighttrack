# Replay — recorded traffic, re-answered by a candidate

A benchmark answers "how good is this configuration on the cases I wrote". The question that comes
up more often is narrower: *production answered these requests last week with one model; what would
have changed if it had been another?* The requests already exist, with the answers that were
actually served. A **replay** asks a candidate the same requests and scores both sets of answers the
same way.

```
lt-runner --model <judge> replay --project <p> --since 7d [--until <ts>] [--name <use-case-or-route>]
    [--served <provider/model>] --candidate <provider/model[@effort]> [--system-prompt-file <f>]
    [--n 100] [--strategy recent|random|stratified] [--score-by auto|judge] --rubric <id>
    [--report <f>] [--report-md <f>] [--no-store-answers]
```

`--since` and `--until` take `7d`, `36h`, `90m` (back from now) or an RFC3339 timestamp. The global
`--model` is the judge. `--candidate` may also be an `http(s)` URL that answers like an
[`http` target](BENCHMARK_FRAMEWORK.md).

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

`scored_by` names the scorer that ran. This build has one — `judge` — so `--score-by auto` resolves
to it, and `--rubric <id>` is required. Any other value of `--score-by` is refused by name.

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
against ([OUTCOMES.md](OUTCOMES.md)). A rubric no model judges reports `not_applicable`; an
unreadable answer is `null`. A replay scored by an untrusted judge is still recorded — the report
says who scored it so the reader can decide.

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
  paired   { n, delta, z, p, mcnemar_p },
  transitions { stable_pass, stable_fail, lost, gained, void },
  flips    { lost[], gained[] },
  aa_floor, status, claim
}
```

- **`paired`** is the existing paired test (`docs/BENCHMARK_FRAMEWORK.md`) over the events both arms
  have a verdict for: `delta` is the mean of *candidate − served*, so a negative delta is the
  candidate doing worse. `z` is `null` when every pair moved by the same non-zero amount (no spread
  to divide by; `p` is then 0). The whole object is `null` when fewer than two events are paired.
- **`status`** uses the run vocabulary unchanged: `regressed` when the delta is negative and
  significant at α = 0.05, `passed` when a pairing exists and it is not, `no_baseline` when there is
  no pairing to test. `passed` means "no significant drop on this cohort", not "equivalent": no
  non-inferiority margin is applied.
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
- **`policy`, `paired.mcnemar_p` and `aa_floor` are `null`** in this build: outcome-reference
  scoring, the exact McNemar test on the flips and the A/A self-disagreement floor are not
  implemented yet. They are `null`, never `0` — the Markdown view prints "not measured".

The command prints the Markdown view (`lt replays show <id>` prints the same one) and exits 0 once
the replay is recorded, whatever its status. There is no `--gate` yet.

## What a replay writes

Three doors and nothing else: `POST /v1/replays`, `POST /v1/scores`, `POST /v1/benchmark-runs`.

- **No event is written.** A candidate's answer exists only on its score (`detail.candidate`), and
  that score carries **no `event_id`** — so traffic counts, limits and outcome pairing cannot see a
  replay. The end-to-end test asserts the event store holds exactly what it held before.
- A served verdict the judge gave during the replay is a verdict on a real event, so it is recorded
  against that event (`kind: rubric`); the next replay of the same traffic reuses it. A reused
  verdict is not written a second time.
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
answers `{ replay_id, served_run_id, benchmark_id, project_id, name, mode }`. The only mode is
`caller`: the server finds or creates the replay benchmark and mints the two run ids; the caller
runs both arms and records them. `POST /v1/benchmark-runs` accepts a caller-chosen run id, so the
replay's id — its candidate-arm run id — is known before the first request is replayed
(`D-residue-5` in [DECISIONS.md](DECISIONS.md)).

`lt-runner replay` therefore needs the **admin key**. Registering needs `operate`, recording the
verdicts needs `ingest` and recording the runs needs `manage`, and `operate` combines only with
`read` — no project key holds all three. That is the same position `lt-runner bench` is in, and it
is deliberate: an `operate` key can register a replay and read one, and cannot record a verdict or
a run, so an agent cannot hand itself a result. A queued mode, in which a worker holding its own
key executes a replay an operate key started, is not built yet.

Read verbs: `lt replays list [--project p] [--name n] [--limit 50]`, `lt replays show <id>
[--project p]`; MCP read tools `list_replays` and `get_replay`. With the admin key the reads need
`project`.

## What a replay cannot tell you

- **It is the judge's view.** Both arms are scored by one judge under one rubric. A judge that
  prefers its own family's phrasing moves the delta. Read `judge.trust` first.
- **Engine defaults.** Events do not record the sampling parameters (temperature, max tokens) a
  request was served with. The candidate runs at the engine's defaults, pinned for repeatability
  where the provider allows it.
- **One configuration disagrees with itself.** Until an A/A replay measures how often, a small
  number of flips in either direction is not evidence of a difference.
- **Single-turn text only.** Tool-calling and multi-turn requests are refused by name and counted;
  if they are most of a use case's traffic, `eligible / of` says so before the delta does.
