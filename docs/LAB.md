# The LightTrack Lab

The Lab is LightTrack measuring a public, renewable LLM task with its own tooling, and publishing
the numbers, including the ones that are unflattering to its judge. `lt demo` replays the latest
recorded run, so anyone can see these exact figures recomputed by their own server in about 15
seconds.

## Lab #2: the same task, 72 new issues, and a judge that could see the answer (2026-12-15)

**Finding: our judge passed its trust bar because its prompt showed it half of the answer. Hide the
answer and the same judge, on the same 288 answers, falls from κ 0.80 ("trusted") to κ 0.43
("untrusted").** Giving it the project's SIG ownership map, which Lab #1 proposed as the fix, changed
nothing we could measure. Lab #1 had the same flaw; its section below carries the correction.

### What went wrong

The benchmark checks the predicted `kind` exactly, so each case carries the maintainers' `kind` as its
expected value, and LightTrack shows a case's expected value to the judge as `REFERENCE / EXPECTED`.
The human label is "`kind` **and** `sig` are both right". So the judge was handed half of the label it
was being calibrated against, and it used it: the Opus judge's reasons cite the reference in
266 of 288 verdicts.

The test that exposes this needs no model. A rule that only compares `kind` with the reference agrees
with the maintainers exactly as well as the best judge:

| Judge, over the same 288 answers | κ, all answers [95%] | Wrong kinds caught | Wrong SIGs caught | Right answers failed |
| --- | --- | --- | --- | --- |
| **No model:** `kind == reference` | 0.807 [0.68, 0.91] | 57 / 57 | 0 / 20 | 0 / 211 |
| Fable, issue only, sees `kind` (the run's judge) | 0.807 [0.68, 0.91] | 55 / 57 | 2 / 20 | 0 / 211 |
| Opus, issue only, sees `kind` | 0.796 [0.67, 0.90] | 52 / 57 | 4 / 20 | 0 / 211 |
| Opus, with the SIG map, sees `kind` | 0.777 [0.64, 0.89] | 51 / 57 | 4 / 20 | 1 / 211 |
| **Opus, issue only, blind** | **0.430** [0.25, 0.61] | 28 / 57 | 4 / 20 | 10 / 211 |
| **Opus, with the SIG map, blind** | **0.443** [0.27, 0.61] | 29 / 57 | 4 / 20 | 10 / 211 |

"Blind" is the same prompt without the reference. Intervals resample issues, not answers, because four
models answered each issue and those answers are not independent. `python scripts/lab/judge_stats.py`
prints this table from the committed files.

### What we can and cannot say

- **The judge is not trusted for this task.** Blind, it misses half of the wrong kinds and 16 of the 20
  answers whose only error is the SIG. Its interval does reach the 0.60 bar, so this is "has not earned
  trust", not "proven bad"; the viewer says about 58 more labels would decide it.
- **The SIG map did not help, as far as this run can see.** Blind, κ moved by +0.01 (95%: −0.06 to
  +0.09); with the reference visible, by −0.02 (−0.06 to +0.02). Lab #1 guessed the judge lacked the
  project's ownership map. That guess is not supported. With only 20 SIG-only errors, a modest benefit
  could still be hiding in the noise.
- **The judge is consistent, not correct.** Re-judging 36 answers three times, unchanged, flipped 1 of
  36 verdicts for each blind judge and none when it could see `kind`. Repeatability says nothing about
  being right.
- **Maintainers' labels are one triage decision, not an oracle.** Some "wrong SIG" answers are defensible.

If you calibrate your own judge, ask what a rule with no model would score on the same labels. If the
answer is "about the same", your κ is measuring the prompt. LightTrack asks this for you since v0.0.13.

### The models

| Target | `kind` accuracy | `sig` accuracy | Maintainers agree with both | Pass rate | p50 latency | Generation cost (list price) |
| --- | --- | --- | --- | --- | --- | --- |
| claude/sonnet@low | 83% | 96% | **81%** | 83% | 8.9 s | $6.35 |
| claude/opus@low | 88% | 92% | 79% | 88% | 9.1 s | $12.66 |
| codex/gpt-5.6-sol@low | 76% | 90% | 69% | 76% | 4.6 s | unpriced (seat) |
| claude/haiku@low | 74% | 89% | 64% | 71% | 9.7 s | $0.32 |

The first three columns need no judge: they compare answers with the maintainers' labels. The pass rate
does use the run's judge, which saw `kind`, so read it as little more than `kind` accuracy. Sonnet and
Opus are one answer apart (58 and 57 of 72), which is not a ranking.

### How it was run

| | |
| --- | --- |
| Items | 72 closed issues, none of them in Lab #1 (its misses suggested the SIG map, so agreement measured on those issues again would be a training score). 42 carry `sig/node`, so this is not an even sample of the project ([`case.json`](../cases/issue-triage/case.json)) |
| Input | As in Lab #1. Prow command lines were removed from 42 bodies; 3 still mention a label in passing (#140644, #141080, #140910) |
| Generation | 4 targets × 72 = 288 answers on the **released v0.0.10 binaries**, 0 errors, 27 minutes |
| Judges | The run's judge was `claude-fable-5-2`. Its seat limit ran out before the comparison, so both compared judges are `claude-opus-5-5`, run with the released v0.0.11 |
| SIG map | Generated from [kubernetes/community](https://github.com/kubernetes/community) `sigs.yaml` at a pinned commit, not written by hand ([`sig-map.md`](../cases/issue-triage/sig-map.md)) |
| Wording | Both compared judges share one description. It drops Lab #1's "against the issue text alone", which would contradict giving one of them a map |
| Spend | $0. List price on subscription seats: about $126 to generate and judge the run, $162 for the judges that saw `kind`, $145 for the blind ones |

**The blind judges were not planned.** We meant to publish only the first comparison, found the flaw
while checking why κ was so high, and added the blind condition. Both are published:
[`recording.json`](../cases/issue-triage/recording.json) holds the blind verdicts that `lt demo` replays,
[`with-reference.json`](../cases/issue-triage/with-reference.json) the others.

### What the Lab found in LightTrack itself

- **`calibrate` called a judge trusted when a rule with no model scored the same.** Nothing in the
  product warned that a case's expected value overlapped the human label. Fixed in v0.0.13: every
  calibration scores the best rule with no model beside the judge and says when the judge is no better,
  and a rubric's `hide_expected` keeps the expected value from the judge
  ([Calibration](CALIBRATION.md#is-the-judge-better-than-a-rule)).
- **A judge run after the benchmark got an interval that was too narrow.** The server resamples κ by case
  for benchmark cells, but a verdict attached to an event counted as independent, so the blind judge's
  interval came out near [0.31, 0.55] and "decided". Fixed with this recording: a verdict that names its
  case is grouped by it.
- **The price book has no entry for the judge or for `gpt-5.6-sol`**, so book-priced totals are lower
  bounds.
- **Fixed in v0.0.11:** a seat's per-model limit was not recognised, `calibrate` went on calling a spent
  seat, and it printed "κ 0.667 < bar 0.60" when the real problem was too few items.
- **Fixed with this recording:** without a GitHub token, `lt demo` would have shown only the first 60 of
  72 issues and so a different κ. It now keeps every verdict and links the issues it could not fetch.

## Lab #1: kubernetes issue triage (2026-12-13)

> **Correction (2026-12-15).** This judge could see the maintainers' `kind` (see Lab #2). On these 144
> answers the rule `kind == reference` alone scores κ 0.536 against the judge's 0.572, and of the 24
> answers whose only error was the SIG the judge caught 4. The verdict "not trusted" stands; the
> explanation offered below, a missing ownership map, was tested in Lab #2 and not supported. The text
> is left as published. Its files are in [`cases/issue-triage/lab1/`](../cases/issue-triage/lab1/).

**Finding: four models triaged 36 real kubernetes issues, and opus@low matched the maintainers
best (81%). The judge, Claude Fable, did _not_ earn trust: Cohen's κ = 0.572 against the
maintainers' labels, below LightTrack's 0.6 bar. A benchmark gate using this judge exits
`4 unverified`, not `0 pass`.** It errs lenient: it passed 21 triages the maintainers labelled
differently, and failed only 2 they agreed with.

### The task

A model reads a kubernetes issue (title and body) and answers one JSON object, `{"kind", "sig",
"reason"}`, choosing `kind/*` and `sig/*` values from the repository's real label taxonomy. The
human ground truth is the kubernetes maintainers' own triage: issues carrying `triage/accepted`,
exactly one `kind/*` and at least one `sig/*` label.

| | |
| --- | --- |
| Items | 36 closed issues, none updated in the 30 days before selection, no kind above 50% ([`case.json`](../cases/issue-triage/lab1/case.json)) |
| Input | `Title: {title}\n\n{body}`, body cut to 4000 characters **after** removing prow command lines (`/kind bug`, `/sig node`, `/assign` …), which would otherwise hand the model its answer in 25 of the 36 bodies |
| Rubric | `wellformed` (JSON, deterministic, weight 1) · `kind` (exact match, deterministic, weight 2) · `triage_correct` (LLM judge, weight 2) · pass at 0.8 · **no floors**, so the judge sees every case ([`rubric.json`](../cases/issue-triage/lab1/rubric.json)) |
| Human label | `triage_correct = 1` when the predicted kind equals the maintainers' kind **and** the predicted sig is one of theirs; labeler `maintainers@kubernetes/kubernetes` |
| Judge | `anthropic/claude-fable-5-2`, through the Claude CLI on a subscription seat |
| Targets | Claude seat: haiku, sonnet, opus at low effort · Codex seat: gpt-5.6-sol at low effort |
| Build | LightTrack `46abfc1` (development build; see "Deviations") |

Issue text is never stored in this repository. Only ids, `updated_at` and labels are; text is
fetched from GitHub by id at run time, and an issue edited since the recording is skipped and
counted.

### Results

| Target | Pass rate | `kind` accuracy | `sig` accuracy | Maintainers agree | Judge `triage_correct` | p50 latency | Generation cost (list price) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| claude/opus@low | 89% | 92% | 89% | **81%** | 0.89 | 8.9 s | $3.34 |
| claude/sonnet@low | 83% | 86% | 81% | 67% | 0.82 | 8.7 s | $1.99 |
| codex/gpt-5.6-sol@low | 81% | 83% | 89% | 72% | 0.81 | 5.3 s | unpriced (seat) |
| claude/haiku@low | 75% | 83% | 75% | 58% | 0.72 | 9.2 s | $0.10 |

"Maintainers agree" is the share of answers whose kind and sig both match the maintainers. "Judge
`triage_correct`" is the judge's opinion of the same answers. The gap between those two columns is
the judge's leniency, row by row. Costs are the list prices the CLI reports for seat calls; no API
money was spent.

### Judge Card

| | |
| --- | --- |
| Judge | `anthropic/claude-fable-5-2` on dimension `triage_correct` |
| n | 144 verdict–label pairs (36 issues × 4 targets) |
| Cohen's κ | **0.572**, `server_computed`: recomputed by the API from stored verdicts and labels, not reported by a client |
| Trusted? | **no**: `kappa_below_bar` (0.572 < 0.600) |
| Confusion | judge pass / maintainers 1: **98** · judge pass / maintainers 0: **21** · judge fail / maintainers 1: **2** · judge fail / maintainers 0: **23** |

Where it errs is informative. The 21 false passes are mostly plausible-but-different triage: bug
reports the models routed to `sig/node` that the maintainers routed to `sig/scheduling` (#143373,
#143789), a failing Windows test the maintainers sent to `sig/api-machinery` (#144060). The judge,
reading the issue alone, cannot know the project's ownership map, and it says "reasonable". That
is a property of the rubric's question as much as of the model: "would a maintainer accept this"
needs the maintainers' routing conventions, which the judge was not given. Lab #2 tests that.

The misses that judge and maintainers agree on are real model errors: #131447 (a cleanup the
models called design/feature), #143043 and #141483 (bugs the models called features), #142211 (the
reverse).

### What the Lab found in LightTrack itself

The first run of the Lab exercised the product on a real workload and surfaced defects. Each is
filed for the next sparks:

- **Answer leakage the run itself caught.** 25 of 36 bodies contained `/kind` or `/sig` command
  lines. The first run was stopped and rerun clean, and the case now declares a
  `strip_line_pattern` that `lt demo` and the Lab scripts apply identically.
- **The runner does not store candidate text.** A compare run persists verdicts, tokens, latency
  and cost, but not what the model answered, so the Lab captured outputs through a pass-through
  shim (`scripts/lab/capture_shim.rs`).
- **The cost guard cannot tell seat calls from paid ones.** `--max-cost` counts list-price dollars
  reported for subscription-seat calls as spend, so a 4-target matrix judged by Fable (about $0.32 a
  judged call) would have halted after two targets. The Lab ran one benchmark per target.
- **A seat refusal is not latched.** The ChatGPT seat refuses `gpt-5.5` ("not supported when using
  Codex with a ChatGPT account"); the runner still attempted all 72 cells of the two `gpt-5.5`
  targets instead of stopping after the first refusal. Those two targets are absent from the
  recording.
- **The quickstart could not boot.** Smoke-testing the built artifact showed the API refused every
  unauthenticated start, so the README's container one-liner and both compose files never worked.
  A loopback bind now boots in dev mode behind a Host-header guard; containers run enforced.

### Deviations

- Lab #1 ran on a development build (`46abfc1`), not on a released artifact. Evidence should come
  from what users install; from Lab #2 on, runs use the released binaries.
- The two `codex/gpt-5.5` targets planned for the ladder produced no rows (seat refusal, above).

## Reproduce it

Replay the recording into your own LightTrack (no API key, about 15 seconds):

```bash
lighttrack-api &   # loopback, dev mode
lt demo            # matrix + a Judge Card per judge, κ recomputed by your server
```

Check the numbers above from the committed files, without running anything:

```bash
python scripts/lab/judge_stats.py          # every judge beside the no-model rule, with intervals
python scripts/lab/lab_stats.py            # the per-model table
```

Re-run the whole Lab live (needs authenticated `claude` and `codex` CLIs; seat-metered; Lab #2 took
about 1,900 judge calls, more than one seat window):

```bash
python scripts/lab/select_issues.py --target 72 --exclude cases/issue-triage/case.json   # a NEW set
python scripts/lab/run_lab.py --state <dir> --start-api --split       # add --api-bin/--runner for a release
python scripts/lab/judge_lab.py --state <dir> --start-api --blind     # the compared judges, blind
python scripts/lab/judge_lab.py --state <dir> --start-api             # the same judges, shown the reference
python scripts/lab/export_recording.py --state <dir> --start-api --blind
```

The procedure, ports and environment are in `scripts/lab/run_lab.py`'s docstring. The schemas are
in [`cases/README.md`](../cases/README.md).

## Cadence

A Lab run follows each release and each notable model launch, at most monthly. Each run replaces
the recording `lt demo` bundles and adds a dated section here. The Judge Card trend is published
whatever it shows.
