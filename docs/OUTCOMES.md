# Outcomes — what happened to an answer after it was served

A judge scores an answer when it is produced. What the world did with that answer arrives later and
somewhere else: the maintainer applied different labels, the support agent rewrote the reply before
sending it, the pull request was merged or reverted, the user clicked thumbs-down. Those facts are
the cheapest ground truth an application has, and most of it is thrown away.

The **outcome ledger** keeps it. An outcome is one row: *this signal was observed about that event
(or that trace), with this value, at this time*.

```json
{
  "id": "o-7f3a",
  "subject": "event:9c1e…",
  "signal": "labels_applied",
  "value": ["bug", "p1"],
  "actor": "maintainer-7",
  "source": "sdk",
  "observed_at": "2026-12-01T10:00:00Z"
}
```

## An outcome is a fact, not a verdict

Nothing on the row says whether the answer was good. `signal` is a name in the application's own
vocabulary — `merged`, `sent_edited`, `thumb` — and `value` is whatever detail goes with it. What a
signal *counts as* is decided separately, by a project-level policy that only a `manage` key can
write.

That split is why the write door takes the **ingest** key. A label is a verdict, and the label door
refuses ingest keys on purpose: the key embedded in a shipped app must not be able to move ground
truth. An outcome is a report of something that happened, from the only party that saw it. The app
can say "the user edited the reply"; it cannot say "and therefore the answer failed"
(`D-residue-3` in [DECISIONS.md](DECISIONS.md)). An app can still report facts that did not happen
— an outcome is as trustworthy as the application that posts it, and the row's `source` and `actor`
say who that was.

The key an *agent* holds is the other case. A key carrying `operate` is refused here with 403
`ground_truth`, as it is on every route that can change what was measured: the thing under
evaluation does not get to report its own results.

| Key | `POST /v1/outcomes` | `GET /v1/outcomes` |
|---|---|---|
| `ingest` | yes | no (needs `read`) |
| `read` only | 403 | yes |
| `read` + `operate` | 403 `ground_truth` | yes |
| admin | yes — must name `project_id` | yes |

## Reporting one

**From the SDK** — the same client, the same key, fire-and-forget like `track`:

```python
lt.track("openai", "gpt-4o", event_id=eid, input_tokens=812, output_tokens=96)
# … later, when the world has answered …
lt.outcome("labels_applied", event_id=eid, value=["bug", "p1"], actor="maintainer-7")
```

```ts
lt.outcome("sent_edited", { traceId, value: finalText });
```

```rust
client.outcome(OutcomeReport::event(&event_id, "merged"));
```

**From a shell or a script:**

```bash
lt outcomes add --subject event:9c1e… --signal merged
lt outcomes add --subject trace:4b2d… --signal thumb --value 0 --actor user-7
```

**Over HTTP:** `POST /v1/outcomes`

| Field | | |
|---|---|---|
| `subject` | required | `event:<id>` or `trace:<id>` |
| `signal` | required | one token, at most 200 bytes |
| `value` | optional | any JSON, at most 16 KiB |
| `actor` | optional | who or what did it; provenance only |
| `observed_at` | optional | RFC3339; defaults to the server's clock |
| `id` | optional | your own id — see *Replays* |
| `source` | optional | `sdk` (default), `cli`, or `connector:<name>` |
| `project_id` | admin key only | a project key derives it |

### Which subject

Name the **event** when you have its id — the SDKs let you choose it (`event_id=` on `track`), so
an application can keep it next to whatever it showed the user.

Name the **trace** when the unit that succeeded or failed is a whole run, or when the event id is
not yours to know: `lt-gateway` mints one event per attempt and returns only
`x-lighttrack-request-id`, which is the trace id of the request ([GATEWAY.md](GATEWAY.md)).

The subject is not checked against stored events. Telemetry is sent asynchronously, so an outcome
can legitimately arrive before the event it is about.

`tool_call:<id>` is **reserved**. It is refused with a 400 that says so, rather than accepted and
filed where nothing reads it; report feedback on a tool call against the trace it ran in.

### Replays

Send your own `id` and the write is replay-safe under the same rule as scores and labels
([API.md](API.md), "Replays"): the identical body is answered 200 with the stored row, and a
different body under the same `id` is a 409. A replay that left `observed_at` to the server is
compared without it — the client could not have known what it was given. The SDKs always send an
id (one is minted when you pass none), so a retried POST is never a second row.

## Reading them

```bash
lt outcomes list --signal merged --since 2026-12-01T00:00:00Z
lt outcomes list --subject trace:4b2d…
```

`GET /v1/outcomes` takes `project`, `subject`, `signal`, `since` (inclusive) and `until`
(exclusive) on `observed_at`, `limit` (default 100, at most 1000) and `cursor`. Rows come newest
observed first; the response is `{ "outcomes": [...], "next_cursor": … }`, and `next_cursor` is
present only when the page was full. The MCP tool is `list_outcomes` (read-only).

## Policies: what a signal means

An outcome policy is a small rule document, written with a `manage` key (or the admin key):

```bash
lt outcomes policy set github-labels --project triage --file github-labels.json
# = PUT /v1/projects/triage/outcome-policies/github-labels   (the file is the body)
lt outcomes policy list --project triage
```

```json
{
  "schema": "lighttrack-outcome-policy/1",
  "signals": { "labels_applied": "reference", "reverted": "fail", "viewed": "ignore" },
  "settle_secs": 3600,
  "precedence": "latest",
  "rubric_id": "rb-issue-triage",
  "dimension": "triage_correct",
  "reference": [
    { "answer_ptr": "/kind", "ref_ptr": "/kind", "op": "normalized_equal" },
    { "answer_ptr": "/sig",  "ref_ptr": "/sigs", "op": "member_of" }
  ]
}
```

| Field | |
|---|---|
| `signals` | signal name → `pass`, `fail`, `ignore` or `reference`. A signal the rule does not name is not read. At most 64. |
| `settle_secs` | how long after the deciding outcome an answer stays **pending**. Default 0. |
| `precedence` | which outcome decides when an answer has several. `latest` (the only value): the newest by `observed_at` among the signals the rule reads. |
| `rubric_id` | the rubric the derived labels are formed under. Optional. |
| `dimension` | the rubric dimension the derived labels score. Omitted = the overall verdict only. |
| `reference` | the comparators for `reference` signals. Required when any signal is a reference, refused otherwise. At most 16. |

A **`reference`** signal carries the correct answer in the outcome's `value`. The served answer
passes when **every** comparator holds. `answer_ptr` points into the event's stored output and
`ref_ptr` into the outcome's `value`; both are RFC 6901 JSON pointers (`""` is the whole document).
An output stored as text is parsed first when the text is JSON, bare or inside one Markdown code
fence, which is what a structured-output call stores.

| `op` | holds when |
|---|---|
| `normalized_equal` | the two values are equal after trimming, lower-casing and collapsing whitespace in strings; arrays and objects are compared member by member |
| `member_of` | the answer's value is one of the reference's values (an array; a scalar is read as a set of one) |

An answer that lacks the compared field fails the comparison. A *reference* that lacks it cannot
decide anything, and the answer is counted as `unusable` with the reason.

**Versions are never edited.** A `PUT` whose rule equals the newest stored one answers that version.
Any other rule becomes version n+1, and the old version and every label derived under it stay as
they were. The name is one token of lowercase letters, digits, `-`, `_` and `.`, at most 64
characters, because it is embedded in a labeler string.

| Key | `PUT …/outcome-policies/{name}` and `POST …/derive` | `GET …/outcome-policies`, `GET /v1/outcomes/coverage` |
|---|---|---|
| `ingest` (+ `read`) | 403 | yes |
| `manage` | yes, its own project only | needs `read` |
| `read` + `operate` | 403 `ground_truth` | yes |
| admin | yes | yes |

## Deriving labels

```bash
lt outcomes derive github-labels --project triage [--version 1] [--dry-run]
# = POST /v1/projects/triage/outcome-policies/github-labels/derive   { version?, dry_run? }
```

Deriving writes one label per **settled** answer:

| Label field | Value |
|---|---|
| `subject` | `event:<id>`: always the event. A `trace:` outcome is resolved to its event first (below). |
| `labeler` | `outcome:<policy>@v<n>` |
| `value`, `pass` | `1.0` and `true`, or `0.0` and `false` |
| `rubric_id` | the policy's |
| `dimensions` | one entry for the policy's `dimension`, with the same value, when it names one |
| `note` | the reference as canonical JSON (sorted keys), for a reference signal |
| `id` | `ol-` + the first 32 hex characters of `sha256("<project>|<policy>|<version>|<event id>")` |

The id is what makes the door idempotent. Deriving again writes only the answers that settled
since, and two derives racing write each label once. The response counts everything it looked at:

| Count | Meaning |
|---|---|
| `written` | new labels |
| `unchanged` | already derived, and the policy still decides the same |
| `superseded` | already derived, and a later outcome now decides the other way. **The stored label stands.** |
| `pending` | the deciding outcome is younger than `settle_secs` |
| `no_signal` | the answer has outcomes, and the rule reads none of them |
| `unusable` | the deciding outcome cannot decide (a reference with no value, an event with no stored output, a reference missing the compared field); `unusable_reasons` carries the first five |
| `unresolved` | the subject names an event that is not stored, or a trace with no successful call |
| `ambiguous` | a trace subject with more than one successful call: which answer it is about cannot be known from the trace id |

Nothing in the last five rows becomes a pass or a fail. A label is never rewritten either: a
calibration may already have counted it. When the outcomes and the ledger disagree (`superseded`),
write a new policy version (a longer `settle_secs` is the usual fix) and derive under it; the new
labels carry the new labeler and the old ones are left alone.

**Trace subjects resolve at derive time.** `trace:<id>` means the one event in that trace with
`status = success`. The gateway records every attempted seat and exactly one of them served the
answer, so this is the event the caller saw. An outcome posted before its event was ingested is
`unresolved` until the event arrives, and is derived on the next run.

**`outcome:` is a reserved labeler prefix.** `POST /v1/labels` refuses a labeler that starts with
it (any case) with a 400, so the outcome partition holds only what a policy derived.

## Measuring the judge against outcomes

```bash
lt judges calibrate --from-labels --judge anthropic/claude-fable-5-2 \
  --rubric-id rb-issue-triage --dimension triage_correct --threshold 0.5 \
  --project triage --label-source outcome:github-labels
# = POST /v1/calibrations/compute   { …, "label_source": "outcome:github-labels" }
```

`label_source` is `human` (the default) or `outcome:<policy>[@v<n>]`. Without a version it means
the policy's newest version, and the stored record names the version it used
(`label_source: "outcome:github-labels@v1"`). The two sources are never mixed in one κ: `human` is
every label a policy did not derive, an outcome source is one policy version's labels and nothing
else. See [CALIBRATION.md](CALIBRATION.md), "Label sources".

The trust rule is the same one (n ≥ 30, at least 10 per class, κ ≥ 0.60). What changes is where the
verdict is reported. `GET /v1/judges/trust` and the benchmark gate keep `trust` measured against
labels people entered, and add the outcome-sourced answer beside it:

```json
{
  "trust": "unknown",
  "outcome_trust": {
    "trust": "untrusted",
    "reasons": ["kappa_below_bar: kappa 0.572 < bar 0.600"],
    "label_source": "outcome:github-labels@v1",
    "calibration": { "kappa": 0.5718, "n": 144, "…": "…" }
  }
}
```

`GET /v1/judges/trust?…&source=outcome` (`lt judges trust … --source outcome`) answers with the
outcome-sourced verdict as `trust`, and `label_source` says so.

### `LIGHTTRACK_OUTCOME_TRUST`

| Value | Effect on `lighttrack-api` |
|---|---|
| `report` (default) | `outcome_trust` is reported and decides nothing. A regression judged by a judge that is trusted only against outcomes still exits 4 (unverified) from `lt-runner bench --gate`. |
| `gate` | when **no** human-sourced calibration exists for the judge, rubric and dimension, `trust` is the outcome-sourced verdict and `label_source` is `outcome:<policy>@v<n>`. A human-sourced calibration, trusted or not, is never overruled. The runner prints `trusted (outcome)` and a `gate:` line naming the policy. |

Any other value is logged as a warning and read as `report`. The default is `report` because no
audit of a policy against a human sample exists yet (`D-residue-4` in
[DECISIONS.md](DECISIONS.md)).

## Status

```bash
lt outcomes status --project triage [--policy github-labels] [--version 1]
# = GET /v1/outcomes/coverage?project=triage
```

```
**outcomes** · project `triage` · policy `github-labels` v1

|                  |     |                                                     |
|------------------|----:|-----------------------------------------------------|
| answers          | 144 |                                                     |
| outcomes arrived | 144 | labels_applied 144 (reference)                      |
| settled          | 144 | pending 0 · no signal 0 · unusable 0 · unresolved 0 |
| derived labels   | 144 | 100 pass · 44 fail                                  |

judge agreement: `anthropic/claude-fable-5-2` on `triage_correct`: κ 0.572 over n=144; passes 21 of 44 corrected answers
outcome trust: **untrusted** (kappa_below_bar)

0 labels entered by hand
```

That block is a real run: the recorded Lab #1 traffic in `cases/issue-triage/` (36 kubernetes
issues × 4 models), with the maintainers' triage posted as 144 `labels_applied` outcomes and the
policy shown above. It reproduces the agreement [LAB.md](LAB.md) publishes with no label entered by
hand, and `crates/api/src/tests_outcomes_lab.rs` holds the numbers.

| Line | Read |
|---|---|
| answers | events with `status = success` in the project |
| outcomes arrived | every outcome, and per signal what the policy makes of it |
| settled | what a derive would decide now. It writes nothing; `pending`, `no signal`, `unusable`, `unresolved` are the rest |
| derived labels | what the label ledger holds for this policy version. Fewer than `settled` means a derive has not run since |
| judge agreement | the newest outcome-sourced calibration per judge and dimension. "passes k of m corrected answers": of the m answers the outcomes failed, the judge passed k |
| outcome trust | that calibration under the trust rule, with its blocker codes |
| labels entered by hand | labels in the project whose labeler is not `outcome:…` |

With no `--policy` the page reads under the most recently written policy. A project with no policy
still answers: answers, outcomes per signal, and the hand-label count.

MCP: `get_outcome_coverage` and `list_outcome_policies`, both read-only. Writing a policy and
deriving are not MCP tools. They change ground truth, and the key an agent holds is refused on them
anyway.

## Limits

- One read covers the newest 50,000 outcomes and 20,000 labels of a project; past that the answer
  says `truncated: true`.
- `settled` and `derived` are recomputed on every read. There is no cached coverage.
- A label is derived per event. Outcomes about a multi-call trace as a whole (`ambiguous`) have no
  label to land on yet.
- Not built: a connector that pulls outcomes from a tracker (`lt outcomes pull`), a batch or
  webhook door, delay percentiles, and an audit of a policy against a human sample.

## Backends

The ledger and its policies are the `outcomes` store surface: SQLite and Postgres serve it,
Firestore does not, and every route above answers 501 there ([PARITY.md](PARITY.md)). On Firestore
`GET /v1/judges/trust` still answers, with no `outcome_trust`, and a calibration with a
`label_source` is refused rather than stored without it.
