# Judge calibration & the drift sentinel

An LLM-as-judge is only trustworthy if it agrees with humans. `lt-runner calibrate` measures that
agreement on a **human-labeled golden set** — Cohen's κ, Pearson, MAE/RMSE, and directional bias —
and declares the judge **trusted** when κ clears a bar. See `docs/BENCHMARK_FRAMEWORK.md` §3 for the
metrics.

But a one-shot number goes stale: a provider model update or a prompt tweak can silently erode
agreement, and you won't notice until benchmarks start looking weird. The **drift sentinel**
(`--watch`) re-runs calibration on a schedule, persists the κ history, and alerts when trust
degrades.

## One-shot calibration

```bash
lt-runner calibrate --file golden.jsonl --rubric "Answer is correct, complete, and grounded." \
  --threshold 0.7 --kappa-bar 0.6
# or a structured rubric:  --rubric-id <rubric-id>
# --samples N   self-consistency (judge each item N× and average, rubric mode)
# --repeat N    repeatability floor (judge each item N× independently, count flips) - see below
# --report out.json   write the full metrics blob, plus one row per item
```

`golden.jsonl` is one `{input, output, human_score, ...}` per line (or a JSON array). `human_score`
is the ground-truth quality in 0..1 the judge is measured against; calibration is **judge-only** — it
re-scores the given outputs, it does not generate. The judge engine is **unbudgeted**, so calibration
runs regardless of ingest limits.

Prefer `--dataset <id>` over `--file`: since M11 the golden set lives in the database, so it can be
listed, re-used, diffed and attributed — see [Where the ground truth lives](#where-the-ground-truth-lives-m11).
Either way the run records a `CalibrationRecord`, which is what makes `lt judges trust` and both
promotion gates able to answer.

## Watch mode (the drift sentinel)

```bash
# daemon: re-judge the golden set every hour
lt-runner calibrate --file golden.jsonl --rubric-id <id> --watch --interval 3600 --project <proj>

# single cycle for an external scheduler (cron / Cloud Scheduler); exits non-zero if untrusted
lt-runner calibrate --file golden.jsonl --rubric-id <id> --once --project <proj>
```

Each cycle:

1. reads the **previous** κ from the scores history (see the reserved rubric below),
2. re-judges the pinned golden set (up to `--jobs` concurrency; κ is identical at any `--jobs`),
3. **persists** this cycle's agreement as a score (below) — which also feeds the API's alerting,
4. computes a **drift verdict** and prints a compact per-cycle line; warnings go to **stderr**.

`--once` runs exactly one cycle and exits, so running "too often" from cron is harmless. It exits with
code **5** when the cycle ends *untrusted* (κ < `--kappa-bar`), so a scheduler/CI step can fail on a
degraded judge. A cycle that measured **nothing** (every judge call failed, n = 0) exits **4** - the
same "unverified" lane as `bench --gate` - posts nothing, and so never becomes the trust fact or the
next cycle's drift baseline. Daemon mode always exits 0 and never dies on a transient cycle error (API briefly
down, one unparseable judge output) — it logs and continues, mirroring `lt-runner schedule`.

### Cron / external scheduler

Idempotency-by-nothing: unlike `schedule`, every watch cycle *does* record a fresh data point, so run
it on a real cadence (hourly/daily), not "as often as possible".

```cron
# daily at 03:00 — alert (non-zero exit) if the judge fell below the trust bar
0 3 * * * LIGHTTRACK_URL=http://127.0.0.1:8787 LIGHTTRACK_KEY=lt_... \
  /usr/local/bin/lt-runner calibrate --once --project myproj \
  --file /etc/lighttrack/golden.jsonl --rubric-id my-rubric \
  >> /var/log/lighttrack-calibrate.log 2>&1 || echo "judge untrusted" | mail -s drift oncall@x
```

## Where the ground truth lives (M11)

A golden set used to be a JSONL file on whoever ran the runner's disk. That file is the **single
input the entire judge-trust argument rests on**, and as a file it could not be listed, re-used by a
second calibration, diffed against last month's, or attributed to the person who graded it — which
is exactly why D15's own calibration carries the caveat "n=12, and ours".

Human verdicts are now rows. A **label** is one person's opinion about one subject:

```bash
# grade a production event in review
lt labels add --subject event:<event-id> --value 0.9 --labeler reviewer@example.com \
  --note "correct and grounded"

lt labels list --project myproj --subject event:<event-id>
```

A label is deliberately **not** a `Score`: a score is what a judge produced (budgeted, costed,
alerted on); a label is ground truth and has none of those. `labeler` is required — a verdict whose
provenance cannot be reconstructed is a number nobody can defend.

| Subject | Means |
|---------|-------|
| `event:<id>` | production traffic a human graded |
| `dataset_item:<id>` | a curated golden case |
| `score:<id>` | a human **reviewing the judge** — the disagreement signal below |

### Calibrating against a stored set

```bash
# the golden set is a dataset + the labels on its items
lt-runner calibrate --dataset <dataset-id> --rubric-id <rubric-id>

# a file still works — as an import route, not the only route
lt-runner labels import --file golden.jsonl --project myproj --labeler "2026 review round"
```

An item with **no** label (or with no stored output to re-judge) is skipped and the count is printed,
never scored `0.0`: an ungraded case is not a case the judge got wrong, and folding it in as a zero
would manufacture a judge regression out of an incomplete labelling pass.

### Promoting a graded event into a golden set

```bash
curl -sX POST "$LIGHTTRACK_URL/v1/datasets/<dataset-id>/items/from-label" \
  -H "authorization: Bearer $ADMIN" -H 'content-type: application/json' \
  -d '{"label_id":"<label-id>"}'
```

The event's text becomes a case and **the human's grade is copied onto it**. Without that copy the
promoted case is an input with no ground truth — the state that makes a "golden set"
un-calibratable in the first place.

## Persistence: the calibration record (and the derived score)

Each completed cycle writes one **`CalibrationRecord`**, keyed by `(project, rubric_id, judge)`:

| Field | Carries |
|-------|---------|
| `kappa` / `pearson` / `mae` / `rmse` | the agreement metrics |
| `n` | pairs measured — kept, so trust resting on 12 cases *reads* as trust resting on 12 cases |
| `kappa_bar` | the bar κ was compared against, stored **beside** it: raising the bar later must not silently re-verdict history |
| `trusted` | the full [trust rule](#trust-is-earned) at the time of measurement - **computed by the API**; a `trusted` sent by the client is ignored, and a `kappa_bar` below the 0.6 floor (`KAPPA_BAR_FLOOR`) can raise the bar but never lower it |
| `dataset_id` / `dataset_version` | what was measured, when it came from a stored set |
| `provenance` | `client_claimed` (a client computed κ and posted it — every `POST /v1/calibrations`, and every pre-WP7 row) or `server_computed` (`POST /v1/calibrations/compute`). A client cannot send `server_computed`: the API overwrites it |
| `dimension` | the rubric dimension measured (`containment`); absent = the overall verdict. Part of the trust key |
| `evidence` | `{human_pass, human_fail, judge_pass, judge_fail, threshold?, agreement?, bias?, repeatability?, baseline?}` — the class balance κ rests on, and what qualifies it ([repeatability](#repeatability-the-judge-against-itself), [the best rule with no model](#is-the-judge-better-than-a-rule)). On a posted record it is built from the `human_pass`/`judge_pass` counts the body sent; absent when none were sent |

| `kappa_lo` / `kappa_hi` | the 95% interval on `kappa`, resampled by case (see [The interval on κ](#the-interval-on-κ)). Only a server-computed record carries one; the API clears them on a posted record |
| `session_id` | the label session this record certifies, when a sprint produced it |

`POST /v1/calibrations` answers 400 for `n = 0`, non-finite metrics, or a `kappa` outside `-1..=1`: a
measurement of nothing is not a result. It also answers 400 when the optional `human_pass` / `judge_pass`
counts show one class on either side - Cohen's kappa is **undefined** there (expected agreement is 1),
neither 1.0 nor 0.0, so the runner reports `UNVERIFIED` (exit `4`), posts nothing and never certifies it.
Since WP7 those counts are **stored** (as `evidence`), because trust now depends on them. The response
carries `low_n` and `trust_reasons` beside the record.

### Trust is earned

A calibration certifies a judge only when **all** of these hold (constants in
`crates/core/src/calibration_trust.rs`, the one place runner, server and this page read them from):

| Rule | Constant | Blocker code when it fails |
|---|---|---|
| κ is defined and `>= max(kappa_bar, 0.6)` | `KAPPA_BAR_FLOOR = 0.6` | `kappa_below_bar` |
| `n >= 30` | `MIN_TRUST_N = 30` | `insufficient_n` |
| the class balance is known | — | `no_class_counts` |
| `>= 10` human labels in **each** class (pass and fail) | `MIN_CLASS_N = 10` | `insufficient_class` |

Why these numbers (registry: *judge-calibration-and-drift / golden-set-agreement-measurement*):

- **κ ≈ 0.6 is the floor**, not a target: it is the decision-shaped, chance-corrected agreement a gate
  needs, and an operator may demand more but never less.
- **A few dozen items pin κ to a usable band** for a roughly balanced criterion; below that every κ
  is an interval, not a point. Real calibrations at n=2 and n=4 came back `trusted` under the old
  rule; `low_n` is now binding rather than advisory.
- **κ is degenerate under extreme class imbalance.** With 3 failures among 33 pairs, one flipped
  verdict moves κ by more than the whole margin it is read against, so each human class needs at
  least ten members. Skewed criteria need low hundreds of items to clear this.
- **Never calibrated is `unknown`, not `trusted`** — and a **client-claimed κ with no class counts
  can never be `trusted`**: nobody, the server included, can see what it rests on. A client-claimed
  record *with* counts can earn trust (the runner's `calibrate` sends them and re-judges the set
  itself, which the server cannot); its `provenance` says whose arithmetic it is.

`GET /v1/judges/trust` and `GET /v1/calibrations` re-apply the **evidence** half of the rule on read
(`CalibrationRecord::earned`): a pre-WP7 row stored `trusted` without class counts, or over fewer than
30 pairs, reads back `untrusted` with its reasons. The stored bar is not re-applied — raising the bar
must not re-verdict history — but a badge the evidence never supported was never earned.

The runner's own verdict (`lt-runner calibrate`, exit `5` when untrusted) uses the same rule, so a
golden set of a dozen items now reports `NOT TRUSTED` however well the judge agrees.

### Calibrating from stored verdicts (server-side, WP7)

When the judge's verdicts and the human labels are both already rows — an online scorer's verdicts on
production events, `score-traces` verdicts on whole traces, and labels on the same events — the
server can pair them and measure the agreement itself:

```bash
lt judges calibrate --from-labels --judge opus --rubric-id <rubric-id> \
  --dimension containment --threshold 0.5 --project myproj [--kind trace] [--dry-run]
# = POST /v1/calibrations/compute
#   { judge, project_id?, rubric_id?, kind?, dimension?, threshold?, kappa_bar? (0.6), dry_run?,
#     label_source? ("human") }
```

- **Judge.** `judge` is `[provider/]model`. It is matched against `scores.scored_by` and recorded
  under its canonical `provider/model` key (a bare `opus` is `anthropic/opus`), which is the key a
  gate looks up. Verdicts a client wrote under the bare spelling are still read.
- **Threshold.** A caller does not choose the pass line of an overall verdict. When `rubric_id` names
  a rubric this server stores and no `dimension` is given, both sides are binarized at **that
  rubric's own `threshold`**, because that is the line the gate decides pass and fail at. Omit
  `threshold`. A different value is refused with 400 (`threshold_not_rubric: …`), since the record
  would certify a pass line the gate never uses; `dry_run: true` still answers at any line and
  records nothing. A dimension has no stored pass line, and a rubric id the server holds no row for
  (a freeform contract digest) has none it can read: both take `threshold`, default 0.7.

- **Subjects.** A pair is one subject carrying both a verdict by `judge` (`scores.scored_by`) and a
  label. Two kinds:
  - an **event** (`subject: event:<id>`). A whole-trace verdict is anchored to its root span, so a
    label on the root event pairs with it. The newest verdict and newest label per event win; older
    verdicts are counted as `superseded_verdicts`.
  - a **verdict itself** (`subject: score:<id>`). This is how a benchmark cell is labelled: a compare
    cell belongs to a run and a case and has no event, so the stored verdict (with the answer it
    kept in `detail.candidate`) is the only thing a person can point at.
    `lt labels add score:<score-id> --value 1 --labeler ann` followed by
    `lt judges calibrate --from-labels --judge <judge> --rubric-id <id>` calibrates a benchmark's
    judge from its own cells. A verdict with neither an event nor a label of its own is counted as
    `unanchored_verdicts`.
- **Rubric.** `rubric_id` narrows the verdicts (`scores.rubric_id`), names the record, and admits only
  labels formed under that rubric or under none. Omitted: verdicts of any rubric, recorded as the
  freeform calibration, paired with rubric-less labels only.
- **Overall or one dimension.** Overall pairs `value/max` with `label.value`; `dimension` pairs
  `detail.dimensions[key].value` with `label.dimensions[key].value`. Both sides are binarized at
  `threshold`. A verdict with no breakdown (every trace verdict written before WP7 — the trace door
  dropped `detail`) is counted as `verdict_missing_dimension`, never scored 0. So is a verdict whose
  dimension the judge answered **not applicable** (`allow_na`, `docs/BENCHMARK_FRAMEWORK.md` §3f):
  there is no judge score on that dimension to agree or disagree with.
- **Response.** `{ recorded, trust, trust_reasons[], low_n?, metrics: {n, kappa|null, degenerate?,
  pearson, mae, rmse, bias, agreement, human_pass, human_fail, judge_pass, judge_fail, threshold,
  kappa_bar}, skips: {...}, scanned: {verdicts, labels}, truncated, baseline?, calibration? }`. A set whose κ is
  undefined (no pairs, one class on a side) records nothing and answers `recorded: false`.
- The record is `provenance: server_computed`, keyed by `(project, rubric_id, judge, dimension)`.
  `GET /v1/judges/trust?...&dimension=containment` reads it; the overall lookup never does.

#### Label sources (M32)

`label_source` on the request says which labels the judge is measured against:

| `label_source` | Labels paired | Stored on the record |
|---|---|---|
| `human` (default) | every label whose `labeler` does not start with `outcome:` | `label_source` absent |
| `outcome:<policy>` | the labels derived by that outcome policy's **newest** version | `outcome:<policy>@v<n>` |
| `outcome:<policy>@v<n>` | the labels derived by exactly that version | the same |

The partition is applied before pairing, so a derived label and a hand label on the same event
never shadow each other by timestamp, and one κ is never a mix of the two. `human` selects what
every computation before M32 selected, so no stored result changes. `scanned.labels` counts the
chosen source only, and the response echoes the pinned `label_source`.

A policy that does not exist is a 404; any other spelling is a 400. `POST /v1/calibrations` (a
client-claimed record) cannot set `label_source`: the server never saw those pairs, so the field
is dropped. Derived labels and the policy that writes them are described in
[OUTCOMES.md](OUTCOMES.md).

The table is **append-only**: a re-measurement is a new row, because the history is what a drift
check reads.

### The interval on κ

A κ of 0.59 over 144 pairs and a κ of 0.59 over 14 are different facts, and a bare number hides
which one it is. Every server-computed record therefore carries a **95% interval**
(`kappa_lo`, `kappa_hi`), and every trust answer carries it read against the bar:

```json
"interval": { "lo": 0.36, "hi": 0.79, "decided": "undecided", "labels_to_decide": 4700,
              "method": "bootstrap_by_case" }
```

- **Resampled by case.** Several targets answer each benchmark case, and their verdicts on one case
  rise and fall together: a hard case fools the judge on all of them. Treating 144 pairs of 36 cases
  as independent gives [0.41, 0.73] on the recorded `cases/issue-triage/lab1` run; resampling whole cases
  gives [0.36, 0.79]. A cell's case is its benchmark and its case index; an event stands alone.
- **Deterministic.** 2,000 resamples (fewer above 2,000 pairs), from a generator seeded with the
  sorted subject ids. The same pairs give the same interval on any machine.
- **`decided`** is `trusted` when the whole interval clears the bar, `untrusted` when the whole
  interval is below it, and `undecided` when it straddles the bar. `labels_to_decide` is a forecast,
  absent when decided: about how many more labels would put the interval on one side, if κ stays
  where it is and the width shrinks with √n.
- **It qualifies the verdict and never changes it.** `trust` is still the point rule above, and
  `gate::decide` does not read the interval. A `trusted` beside `undecided` says the next
  measurement could reverse it. An undecided interval does not block a gate
  ([DECISIONS.md](DECISIONS.md), `D30`).

`lt judges trust`, the viewer's Judge Card and the gate report's judge line all print it. A record
too thin or too one-sided to resample (fewer than two cases, or most resamples with one class on a
side) has no interval, and none is invented.

The reserved-rubric `Score` still exists and is still posted — but it is now **derived from the
record**, not the other way round. It is kept for exactly one reason: every `POST /v1/scores` feeds
the API's rolling `score_drop` detector, so a degrading κ rides the existing alert channel with no
parallel alerting built (see below).

```
lt:calibration:<provider>/<model>        e.g.  lt:calibration:anthropic/haiku
```

| Score field | Carries |
|-------------|---------|
| `rubric`    | the reserved name above (per judge model) |
| `value`     | Cohen's **κ** for this cycle |
| `max`       | `1.0` |
| `pass`      | **trusted** (κ ≥ `--kappa-bar`) |
| `reasoning` | a compact JSON blob of the full metrics |
| `scored_by` | `<provider>/<model>` of the judge |

### Asking whether a judge may be believed

```bash
lt judges trust anthropic/claude-haiku-4-5 --project myproj --rubric-id <rubric-id>
lt judges history --project myproj          # the κ series, newest first
```

```
GET /v1/judges/trust?project=&rubric_id=&judge=[&dimension=][&source=human|outcome]
→ { "trust": "trusted" | "untrusted" | "unknown", "reasons": ["code: sentence", …] | absent,
    "calibration": { … } | absent,
    "baseline": { "rule", "kappa", "judge_kappa", "lo"?, "hi"?, "n", "standing", "message"? } | absent,
    "label_source": "human" | "outcome:<policy>@v<n>" | absent,
    "outcome_trust": { "trust", "reasons"?, "calibration"?, "label_source" } | absent }
```

`trust` is decided by the newest calibration measured against labels **people entered**
(`label_source: "human"`). `outcome_trust` is the same question answered from an outcome policy's
derived labels, when such a calibration exists (M32). It is reported beside `trust` and never
merged into it. `source=outcome` puts the outcome-sourced verdict on top instead. On a server
started with `LIGHTTRACK_OUTCOME_TRUST=gate`, `trust` falls back to the outcome-sourced verdict
when no human-sourced calibration exists, and `label_source` names the policy version that
answered ([OUTCOMES.md](OUTCOMES.md)).

Three-valued, and **`unknown` is not `untrusted`**: a judge nobody has measured has taken no check,
not failed one. The deciding record travels with the verdict, because "untrusted" alone is not
actionable — κ, the bar it missed and the `n` it rests on are what say whether to recalibrate or to
change judges.

The judge is looked up under its **canonical key**: `judge=claude-haiku-4-5` and
`judge=anthropic/claude-haiku-4-5` are one judge, and a benchmark whose `judge_model` is a bare name
finds the calibration the runner recorded under `anthropic/<name>`.

The lookup is **exact on the rubric, `NULL` included**. A rubric never inherits the freeform
measurement, nor a sibling rubric's: "good" means a different thing under a different set of
criteria, and a gate that borrowed one rubric's κ for another would be the uncalibrated gate wearing
a trusted badge. The same rule makes a **new rubric version start `unknown`** — a version is a new
row with a new id, so `GET /v1/rubrics/:id` reports `active: false` on it until something is measured
against that version specifically.

### Gates consult it

`GET /v1/benchmarks/:id/gate` and `POST /v1/projects/:id/prompts/:name/promote` both look the judge
up for the `(rubric_id, judge_model)` the benchmark names, and report `judge_trust` in their response
**even when nothing blocks** — a green badge produced by an unverified instrument should say so on
the way through.

A project carrying `require_trusted_judge` is **refused with 409** when trust is `untrusted` or
`unknown`:

```bash
curl -sX PUT "$LIGHTTRACK_URL/v1/projects/myproj" -H "authorization: Bearer $ADMIN" \
  -H 'content-type: application/json' -d '{"require_trusted_judge": true}'
```

Default **off**: turning it on retroactively would block every existing deployment's gates on the day
it upgraded, nothing having been calibrated yet. And `force` on a prompt promotion does **not** clear
this refusal — `force` is a flag on the promoting request, set by exactly the person who wants the
promotion, while `require_trusted_judge` is a policy an admin set on the project. Letting the former
beat the latter would make the policy decorative. The escape hatch is the deliberate one: calibrate
the judge, or clear the flag.

### Verdicts a human should look at

```bash
curl -s "$LIGHTTRACK_URL/v1/scores?project=myproj&needs_review=1"
```

Returns the verdicts worth a person's attention, most-decisive reason first: a human graded the same
subject and **disagreed** (or agreed on the number and not on the pass/fail), the judge flagged an
injection, split across its own samples, hit a dimension floor, showed position bias, failed to parse
some samples, or landed within a hair of the pass threshold — where a re-run flips the gate and
nobody knows why. Every one of those signals already existed on the row; none of them was reachable
as a question.

### Querying the history directly

```bash
lt judges history --project myproj --limit 50
# or: GET /v1/calibrations?project=myproj&limit=50&cursor=<opaque>
```

The sentinel reads the previous cycle's κ through the same `(rubric, judge)` lookup — one indexed
read, replacing a client-side scan of the newest 500 scores that silently returned "no baseline" the
moment a busy project pushed the last calibration off that page, quietly disabling drift detection
exactly where it was needed most.

## Label sprint: a queue the server owns

`lt labels add score:<id>` records one opinion and leaves three choices to whoever is typing: which
cells to label, whether to read the judge's verdict first, and when to stop. Each one bends κ before
any statistic is computed. A **label session** takes all three away.

```bash
lt labels sprint --benchmark <benchmark-id> --labeler ana        # 40 items, blind
lt labels sprint --resume <session-id>                           # the same queue, after a quit
lt labels sessions --project myproj                              # sessions, newest first
```

The sprint runs in line mode on stdin and stdout, so it works over SSH and from a piped answer
file. Each item prints the case input, the candidate's answer and the rubric, then reads one key:
`p` pass, `f` fail, `n` add a note to the next answer, `s` skip for now (it comes back after the
rest), `q` quit. End of input is a quit. `--budget N` changes the queue size, `--matrix <id>` picks
an older comparison, `--dimension <key> --threshold <t>` measures one dimension, and `--show-judge`
opens a session that is not blind. It ends by printing the weighted 2×2 table, κ with its interval,
the verdict the gate now reads, and one next-step line.

```
POST /v1/label-sessions            { benchmark_id, labeler, matrix?, budget?, dimension?, blind? }
GET  /v1/label-sessions/{id}/next  the first unanswered item
POST /v1/labels                    { subject, value, pass, labeler, session_id }
POST /v1/label-sessions/{id}/finish
```

- **The queue is sampled once.** Up to `budget` cells (default 40) of the benchmark's latest
  comparison: half from the cells the judge failed and half from those it passed (all of a side that
  is smaller), one cell per case before any case gives a second, in an order pinned at creation. A
  uniform 40 from a run that passed 82% of its cells would hold seven judge-fail cells, and the trust
  rule needs ten human labels of each class. Cells with no stored answer (`no_candidate`) or with a
  label already (`already_labelled`) are left out and counted on the session.
- **κ is reweighted to the population.** Twenty answers stand for the 26 cells the judge failed and
  twenty for the 118 it passed; each counts for its side's population over its side's answers, and
  the interval resamples whole cases under the same weights. The record's `n` and class counts are
  the labels actually given, which is what the sample minimums are about.
- **Blind unless asked.** `next` carries the case input, the candidate's answer and the rubric. It
  carries no verdict, score, reasoning or judge name, and the two sides of the queue are shuffled
  together so position says nothing. `blind: false` adds a `judge` block to each item, and such a
  session **never writes a calibration** (`not_recorded: not_blind`): a person who read the verdict
  first is measuring their agreement with what they just read.
- **A session's sample is fixed.** `POST /v1/labels` with a `session_id` is a 409 for a subject
  outside the queue, for a cell already answered in the session, and for a session that has ended.
- **Partial evidence never certifies.** `finish` writes the session's calibration when the whole
  queue is answered. Called earlier it writes nothing, says how many items remain, and withholds κ
  from a blind labeler, so there is no stopping when it looks good. A second `finish` returns the
  same record.
- **A hopeless session stops early.** After each answer the server asks whether κ could still reach
  the bar if every unanswered cell were answered as the judge decided. When it could not, `next`
  answers `stop: futile` with the labels saved, and `finish` records an `untrusted` calibration. If
  the answers so far have one class on a side, κ is undefined and the record carries the bound
  instead: the most the session could still have reached.

The record is `provenance: server_computed` for the **overall** verdict at the rubric's own pass
line, with `kappa_lo`, `kappa_hi` and the `session_id` that produced it, and the trust rule above
reads it like any other. The judge's side of a cell is its verdict's own pass flag, which is what a
run's pass rate counts. `dimension` measures one rubric dimension instead; no gate reads a dimension
record. On Firestore the session routes answer 501 (`label_sessions` is refused there); labels and
`--from-labels` still work.

`finish` ends with one of three next steps: `decided` (the interval clears the bar), `undecided`
with about how many more labels would settle it, or `stop` (the interval is under the bar, or the
session was futile): more labels will not fix this judge.

## Corrected pass rate: what a person would have scored it

A comparison's pass rates are the judge's. Once some of its cells carry a human label, the judge's
error on those cells can be measured and taken out of each target's rate:

```
lt benchmarks corrected <benchmark_id> [--matrix <id|latest>] [--baseline <target>]
GET /v1/benchmarks/{id}/corrected?matrix=&baseline=        (MCP: get_benchmark_corrected)
```

Per target it prints the judged rate, the labels used, the corrected rate with a 95% interval, and
a status. On the recorded issue-triage run with every cell labelled: haiku 75.0% judged, 58.3% by
people; sonnet 83.3% and 66.7%; opus 88.9% and 80.6%; gpt-5.6-sol 80.6% and 72.2%.

**The estimate.** A target's cells are split by the judge's own verdict. Inside each side, the
labelled cells give the share a person passes; the corrected rate is those two shares weighted by
how many cells each side has. Labels are read at the rubric's pass line when they carry no pass
flag, and the newest label on a verdict stands.

**The interval.** Each side that is only partly labelled contributes a plus-two share (one phantom
pass, one phantom fail) as the centre and variance of its part, with the survey variance
`p(1-p)/(n-1)`, the finite-population factor `1 - n/N`, and a Student's t quantile. A fully
labelled side is known and adds no width, and the interval never leaves what the unlabelled cells
could still make true, so labelling every cell gives the human rate exactly. Drawing 12 or 24
labels per target from the recording 2,000 times, the interval contains the all-labels rate in at
least 95% of draws (`crates/core/src/stats/corrected_tests.rs` holds that; the plain normal
interval covered 91.5% on one target and was replaced).

**It reports before it estimates.**

| `status` | When | What the row carries |
|---|---|---|
| `ok` | at least 10 labels on the target, and each side of the judge that has cells has a label | corrected rate, interval, and `more_labels_for` (about how many more labels bring the interval inside ±5 points) |
| `insufficient_labels` | fewer than 10 labels on the target | the judged rate only |
| `stratum_unlabelled` | one side of the judge has cells and no label | the judged rate only: correcting would assume the judge right exactly where nobody checked |

A label session draws 40 cells across all targets, so one session usually leaves each target near
the 10-label floor. The rows say so; a second session, or `--budget`, fills them.

**`--baseline <target>`** adds a paired test on the cases a person labelled for both targets
(`source: label`), printed beside the judged difference. On the full recording against opus:
sonnet −13.9 points (z −2.38), haiku −22.2 points (z −3.16). Under 10 such cases the row says
`insufficient_pairs` and runs no test: three cases that all moved would otherwise print p = 0.

**What it does not do.** It is computed on read from the labels the project holds now; nothing is
stored on the run. No gate, run status or exit code reads it. It corrects the pass rate, not the
mean score (people give pass or fail). The viewer's diff page shows it under each run card when the
status is `ok`.

## Judge forge: would another pass line fix this judge?

A sprint can end with `stop`: the judge does not agree with people well enough, and more labels
will not change that. The cheapest thing to try next is the pass line. A judge whose scores rank
answers well but whose rubric draws the line in the wrong place is fixed by moving the line, and
that costs no judge call: the stored scores are read again at another threshold.

The danger is obvious once said. Try ten thresholds against the labels, keep the best, and it will
look better whether or not it is. So the labels are cut in two first.

```
lt judges forge --rubric <id> --judge <model> [--benchmark <id>] [--thresholds 0.5,0.6,...]
lt judges forge --split <id> --unseal --trial <trial_id>
lt judges forge --split <id> --accept
lt judges forge --split <id>                    # the split and every trial on record
```

1. **Split** (`POST /v1/label-splits`). The labelled pairs of the rubric and judge are cut into a
   *train* half and a *sealed* half. The cut is a rule, `sha256(rubric_id ":" case_key)[0] & 1`:
   no seed, no reroll, and every cell of a case in the same half. The answer describes the stock
   judge on the train half and gives only counts for the sealed half. It refuses (409
   `insufficient_labels`, with both halves' counts) unless each half holds 30 pairs and 10 of each
   human class.
2. **Try** (`POST /v1/judge-trials`). Each threshold (default 0.50 to 0.95 in steps of 0.05) is
   scored on the train half and stored as one trial row. Any number may be tried; that is what the
   train half is for. A line at which the judge passes or fails everything is listed as not tried.
3. **Unseal** (`POST /v1/label-splits/{id}/unseal`). One trial is read on the sealed half beside
   the stock judge, **once**. `better` means the candidate's κ there exceeds the stock judge's;
   anything else, including a half where either cannot be measured, is `not_better`. A second call
   is a 409 that carries the stored result.
4. **Accept** (`POST /v1/label-splits/{id}/accept`, admin key). Only after `better`: mints the next
   version of the rubric at that threshold, the same new-row-new-id a hand-made version is.

**Forge never certifies.** No step writes a calibration. The new rubric version is `unknown` like
every new version, and earns trust the way every judge does: a run under it, then a label sprint.
A benchmark defined by a spec file takes the change as an edit (`threshold:` under `rubric:`),
since a spec defines its own rubric; the command prints that line.

**What the one look is worth.** The sealed half is the same cases for every split of a rubric and
judge, because the cut is a rule. A second split can be unsealed with another candidate, and its
result says so (`prior_unseals`): every look after the first is weaker evidence, and nothing hides
that it happened. The same labels can also be read through `POST /v1/calibrations/compute` with
`dry_run`, so the seal is a discipline the record keeps, not a lock.

On the recorded issue-triage run with every cell labelled, the overall verdict reads κ 0.593 at
the rubric's 0.8, 0.677 at 0.85, 0.697 at 0.9 and 0.611 at 0.95 over all 144 pairs. That curve is
what a search over thresholds sees, and the reason the answer is checked on the half it did not.

### Another judge as the candidate

A pass line can only re-read the scores a judge already gave. `lt-runner judge-forge --split <id>
--judge <provider/model[@effort]>` asks the other question: would a different judge agree with
these labels? Its output has this shape (the candidate's numbers here are illustrative):

```text
judge-forge: re-judging 60 train-half answer(s) of split b68cb0cb-… with openai/gpt-x (stock judge: anthropic/claude-fable-5-2)
train half, pass line 0.80:
  stock     anthropic/claude-fable-5-2: kappa 0.370 (95% 0.04 to 0.70)
  candidate openai/gpt-x: kappa 0.512 (95% 0.21 to 0.80)  (+0.142 vs stock)
  on 60 item(s), the same for both. trial 37987b8c-…
```

- The runner reads `GET /v1/label-splits/{id}/items`: each train-half case and the answer the
  stock judge scored, **and nothing else**. No label, no stock verdict or reasoning. The labels
  never leave the API.
- It judges every answer with the candidate under the split's rubric, directly and unbudgeted
  like every judge call (never through `lt-gateway`), and posts one verdict per item to
  `POST /v1/judge-trials` (`judge` + `verdicts`). The API computes κ against the labels and stores
  one `judge_model` trial. All or nothing: if one item cannot be judged, nothing is posted, and
  the API refuses a set that is not exactly one verdict per item.
- `stock_on_same` is the stock judge re-read on exactly the items the candidate judged. An answer
  that was stored clipped, or whose case is no longer in the benchmark's inline dataset, cannot be
  shown to a judge; it is left out of both and counted in `unservable`.
- **It is a train-half reading and stays one.** Sealed-half answers are never served, so a
  `judge_model` trial cannot be unsealed (409) and `--accept` has nothing to mint. One judge tried
  once is a fair reading; the best of several flatters itself, and the record keeps every trial.
  To earn trust for the new judge: set it as the benchmark's `judge_model`, rerun, and run a label
  sprint on that run.

Rows land in `label_splits` and `judge_trials` (surface `judge_forge`: full on SQLite and Postgres,
501 on Firestore).

## Alerting: riding the existing `score_drop` channel

The sentinel builds **no parallel alert channel**. Two complementary signals cover drift:

1. **Immediate, per-cycle (runner-side).** Right after a cycle the runner compares this κ to the
   previous run's κ:
   - κ **below the bar** → `ALERT untrusted` on stderr, and `--once` exits `5`.
   - κ still above the bar but **dropped by more than `--drift-threshold`** (default `0.15`) vs the
     previous run → `WARN drift` on stderr (an early warning before it crosses the bar).

   This fires on the **very next** bad run — no warm-up window needed.

2. **Server-side, over the window (the existing alert machinery).** Every `POST /v1/scores` feeds the
   API's rolling `score_drop` detector, keyed by `(project, series)` - for a calibration score the series is
   `lt:calibration:<judge>[:<rubric_id>]`, never the rubric's own quality series. Because calibration κ is posted
   as scores under the reserved rubric, a **degrading κ trend rides the configured alert channels
   automatically** (webhook / ntfy / email) — the same path that catches a quality regression on any
   rubric. No calibration-specific wiring.

Configure the server-side channel on the **API** (see `docs/ALERTS.md`); the relevant knobs:

| Env (on the API) | Meaning | Default |
|------------------|---------|---------|
| `LIGHTTRACK_ALERT_WEBHOOK` / `LIGHTTRACK_ALERT_NTFY` / `LIGHTTRACK_ALERT_RESEND_KEY` | delivery channels | — |
| `LIGHTTRACK_ALERT_SCORE_WINDOW` | rolling per-(project,rubric) score window | `20` |
| `LIGHTTRACK_ALERT_SCORE_MIN_SAMPLES` | min cycles before a regression can trip | `8` |
| `LIGHTTRACK_ALERT_SCORE_DROP` | recent-vs-baseline mean drop that trips `score_drop` | `0.15` |

> Because the server-side detector needs `LIGHTTRACK_ALERT_SCORE_MIN_SAMPLES` cycles to warm up, the
> runner's immediate per-cycle check is what gives you a same-run signal; the server-side channel is
> what turns a sustained slide into a delivered webhook/email once enough history exists.

## Flags (watch mode)

| Flag | Meaning | Default |
|------|---------|---------|
| `--watch` | run the sentinel as a daemon | off |
| `--once` | run a single cycle and exit (implies watch); non-zero exit if untrusted | off |
| `--interval <secs>` | seconds between daemon cycles | `3600` |
| `--kappa-bar <κ>` | trust bar; κ below it ⇒ untrusted | `0.6` |
| `--drift-threshold <Δ>` | warn when κ drops more than Δ vs the previous run | `0.15` |
| `--project <id>` | project to attach the record + scores to / scope the history read (else derived from the API key) | — |
| `--dataset <id>` | calibrate against a stored dataset's items + their labels, instead of `--file` | — |
| `--threshold <t>` | pass/fail cutoff for binarizing scores (drives κ) | `0.7` |
| `--samples <n>` | judge each item n× and average (rubric mode) | `1` |
| `--repeat <n>` | one-shot only: judge each item n× (2..=10) independently and report the flip rate - see [Repeatability](#repeatability-the-judge-against-itself) | off |

## Is the judge better than a rule?

κ says the judge agrees with people. It does not say the judge is what agrees. In Lab #2
([LAB.md](LAB.md)) our judge reached κ 0.807 over 288 answers and passed the trust bar. A rule with
no model in it, "the answer's `kind` equals the reference `kind`", scored 0.807 on the same answers.
The judge's prompt had shown it the expected `kind`. With that hidden, the Opus judge on the same
answers fell from κ 0.796 to 0.430.

So every calibration also scores the best of a few simple rules on the same labelled pairs, and says
when the judge is not better than it. There are two levels:

| `standing` | Meaning | What is printed |
|---|---|---|
| `no_better` | the rule's κ is at least the judge's | "No better than a rule: ..." |
| `not_shown` | the judge is ahead, but the 95% interval of the difference reaches zero (or could not be formed) | "Not shown to beat a rule yet: ..." |
| `beaten` | the judge is ahead and the whole interval says so | nothing; the viewer notes "Beats the `kind` check alone (0.36)" |

Lab #1 is the second level: the judge scored 0.572 and the `kind` check 0.536 over 144 answers, which
is a lead that those labels cannot tell from luck.

### The four rules

| `rule` | Passes an answer when |
|---|---|
| `check:<dimension>` | the rubric's own mechanical dimension (`exact`, `regex`, `json_valid`, ...) scored at or above the pass line |
| `expected:equal` | the answer equals the case's expected value (trimmed, ignoring case; or the same JSON) |
| `expected:json_value` | some field of the answer's JSON equals the expected value |
| `expected:contained` | the expected value appears in the answer's text |

Model-judged dimensions are never a rule, and neither is `grounding`, whose claims a model extracts.
A dimension calibration leaves its own dimension out. Picking the best of several rules flatters the
rule slightly, which is the cautious direction, and the list is kept this short so it stays slight.

### What to do about a warning

1. **Hide the expected answer.** A judge is shown the case's expected value when there is one. Make a
   new rubric version with `hide_expected: true` (see `docs/BENCHMARK_FRAMEWORK.md`), judge again and
   calibrate that version. Mechanical checks still read the expected value.
2. **If the rule really is enough, use the rule.** A mechanical dimension costs nothing and never
   drifts.
3. **If the judge is ahead but not shown to be, label more.** The interval narrows with more cases,
   not with more answers to the same cases.

### It never changes trust

`trusted`, its reasons, every exit code and the gate read what they read before. A judge that only
matches a rule still agrees with people, so a gate that reads it is not wrong. What is unproven is
that the judge adds anything.

### Where it is measured

- **On the server** (`lt judges calibrate --from-labels`, dry runs included). `check:*` reads the
  judge's stored verdict. `expected:*` needs a benchmark cell: the expected value comes from the
  benchmark's case and the answer from the one stored on the verdict, skipped when it was truncated.
- **In the runner** (`lt-runner calibrate`, one-shot and `--watch`). Read from the first run of each
  item, at no extra judge call, and posted as `evidence.baseline`. The server checks its ranges and
  keeps it as sent. Items are grouped by the part of `note` before `|` when every item has one
  (`36|claude/opus`), and by equal input otherwise.
- **In a label sprint** (blind sessions). A sprint draws half its queue from the cells the judge failed
  and reweights κ to the whole run; the rule is weighted the same way, so both figures describe the run
  and not the sample.

A rule is compared only on the pairs it could be scored on, so `n` and `judge_kappa` can differ from
the record's own. Below 30 such pairs, or when no rule agrees with people better than chance, there
is no `baseline` key.

The stored record carries `evidence.baseline`: `{rule, kappa, judge_kappa, lo?, hi?, n}`, where
`lo`/`hi` is the 95% interval of judge κ minus rule κ, resampled by case. The compute answer and
`GET /v1/judges/trust` add `standing` and `message` in a top-level `baseline`. `lt judges trust`, the
MCP tool `get_judge_trust`, the viewer's Judge Card, the Judge Card of `lt demo` and the runner's
summary and `--report` all print that same `message`.

## Repeatability (the judge against itself)

Agreement is judge-vs-human; drift is judge-now-vs-then; **repeatability is judge-vs-itself**. Judge
the same items N times with everything identical - prompt, model, rubric, threshold - and count the
items whose binarized verdict was not the same every time. That share is the **floor**: a κ
difference between two judges, two rubric versions or two weeks that is smaller than the flip rate is
noise, not a finding.

```bash
lt-runner calibrate --dataset <id> --rubric-id <id> --repeat 3
#   judging 72 items x 3 = 216 calls (κ from run 1; runs 2..3 measure flips)
#   ...the usual per-item table and κ summary...
#   repeatability: 4/70 items flipped (6%) over 3 runs  excluded: 2
#     containment: repeatability: 9/70 items flipped (13%) over 3 runs  excluded: 2
```

- **N is 2..=10**; anything else is a usage error. The judge bill is multiplied by N, and the run
  says so before the first call.
- **κ comes from the first run.** `--repeat` never changes the κ (or the trust verdict) you would get
  without it; runs 2..N only feed the flip count.
- **An item flips** when its verdict at `--threshold` differs across its N runs. An item whose judge
  call failed in any run - or, for a dimension, that had no score in some run (voided or N/A) - is
  **excluded** and counted apart: a missing verdict is neither a flip nor a steady one.
- **Per dimension, never only per judge.** Every model-judged dimension (`llm`, `grounding`) gets its
  own line; mechanical dimensions are scored by code, cannot flip, and are left out.
- **Not with `--samples > 1`**: an averaged draw hides exactly the disagreement this measures, so it is
  a different instrument and the combination is refused. Not with `--compare-batch`, `--watch`/`--once`
  or `--via-queue` either.

The overall flip rate is recorded as `evidence.repeatability` (`repeats`, `items`, `flipped`,
`flip_rate`) on the calibration record `calibrate` posts; the server range-checks it and keeps it as
sent. It is client-reported, like the class counts beside it, and it does **not** enter the trust
rule. `calibrate` posts only the overall record, so per-dimension flip rates live in the printed
summary and in `--report` (`repeatability.dimensions`). The viewer's Judge page shows a **Flips**
cell (`12% (3 runs)`, or `—` when never measured), and `lt demo`'s Judge Card prints a `flips` line
only when one was measured.

`--report out.json` carries one row per item in input order - `index`, `note`, `human`, the first
run's `judge` and `pass`, its `dimensions` and `reasoning`, every run's score in `runs` (with
`--repeat`), or `error` when the judge call failed - beside the unchanged aggregate keys, so the
items the judge disagreed with people on can be read without re-running it.

## Batch comparison (`--compare-batch N`)

A different question from κ. Calibration asks *does the judge agree with a human?*; this asks *does
judging N cases per call give the same answer as judging them one at a time?* Batching amortizes the
~59k-token per-call context across a batch (§3c of BENCHMARK_FRAMEWORK), but a judge that sees several
cases at once may anchor on them — and whether that matters depends on your rubric, your judge and how
alike your cases are. So it is measured, not assumed.

```bash
lt-runner calibrate --file golden.jsonl --rubric-id <id> --compare-batch 4 --threshold 0.7
```

Requires `--rubric-id`: batching is only implemented for structured rubrics. The file is the ordinary
calibration format, so `human_score` must still be present to parse — but this mode **ignores its
value**, because it compares the judge against itself rather than against a human. A set you already
calibrated is therefore the natural one to reuse.

The design is **paired**: the same items go through both methods, so every difference is a method
difference rather than a sampling one, and `stats::paired` applies directly. It reports every item,
then four numbers:

| number | what it decides |
|---|---|
| per-case mean \|Δ\| | how much an individual verdict moves — matters if you read case-level scores |
| mean Δ + paired p | whether the *aggregate* moved — matters for a gate, which compares means |
| pass/fail flips | how many cases crossed the rubric's threshold; a 0.02 move is irrelevant unless it crossed |
| calls / cost | what you are buying |

**The per-item table is the point.** An aggregate cannot show the *shape* of a difference. On a weak
judge the batched scores collapsed onto tiers — every good answer on exactly 1.000, every half-answer
on 0.833 — which is a judge grading on a curve, not a small bias, and only the table makes it visible.

Two deliberate behaviours worth knowing:

- **The verdict leads with effect size, not the p-value.** A golden set is small, so the paired test is
  underpowered by construction: a real, large shift can sit at p ≈ 0.06 for want of items. Reading that
  as "no effect" is exactly backwards, and a tool that says "looks fine" because it could not detect
  the problem is worse than useless. Whenever a verdict rests on *not* having detected a shift and
  `n < 30`, it prints the low-power caveat alongside it.
- **A dropped item names its reason.** If a whole batch call fails — a truncated response is the usual
  cause — that is a *result about batching at that size*, not a glitch to summarize as a count.

The batch size is clamped by the same response budget `bench --batch` uses (`cases × llm_dimensions`),
and the report names the size actually measured. A calibration that blessed a batch size the benchmark
would never run would be worse than none.
