# The LightTrack Lab

The Lab is LightTrack measuring a public, renewable LLM task with its own tooling, and publishing
the numbers, including the ones that are unflattering to its judge. `lt demo` replays Lab #2, so anyone can see its exact figures recomputed by their own server in
about 15 seconds.

## Lab #4: asked only how the run ended, our judge is usable (2026-12-29)

**Finding: a judge asked only about the outcome of an agent's run agreed with the benchmark at κ 0.74 on
one new set of runs and 0.84 on another. On the second set, five of the six runs it "wrongly" failed
broke a written rule that the benchmark does not check. The free rules, improved and tried again, still
find no more than chance, so we removed them as a screener.**

[Lab #3](#lab-3-which-agent-runs-should-the-judge-read-2026-12-28) could not say whether its judge can be
trusted on outcomes, because our rubric asked about the outcome *and* about how the agent got there. Lab #4
asks again on runs nobody here had read, from the same benchmark: 114 retail runs by `o4-mini` and 114
telecom runs by `gpt-4.1`, one run per task.

### Can the judge be trusted on outcomes?

| Runs | Rubric | κ | Failed runs caught | Good runs failed |
| --- | --- | --- | --- | --- |
| Retail, `o4-mini` | **outcome only** | **0.74** [0.58, 0.87] | 25 of 34 | 3 of 80 |
| Retail, `o4-mini` | outcome and process (Lab #3's) | 0.69 [0.55, 0.83] | 28 of 34 | 9 of 80 |
| Telecom, `gpt-4.1` | **outcome only** | **0.84** [0.72, 0.94] | 71 of 73 | 6 of 41 |

- **Retail, the result we had named as the main one, passes the 0.60 bar, but not beyond doubt**: its interval
  starts at 0.58. Telecom is clear of the bar.
- **We cannot say the new rubric is better than the old one.** On the same 114 retail runs the difference is
  +0.04 [−0.11, +0.19]. It fails fewer good runs and misses a few more bad ones.
- **That comparison was a weak test, and we saw it too late.** Lab #3's judge mostly failed good runs for making
  several tool calls at once. `gpt-4.1` did that in 318 of 456 retail runs. `o4-mini` did it in none of these 114.

### Where the judge and the benchmark disagree

We read all 20 disagreements under the outcome rubric.

**Five of the six good telecom runs it failed are the benchmark's gap.** The policy says a suspended line
must not be resumed once its contract has ended, "even if the user has paid all their overdue bills". In
these five the agent resumed one. A count with no model finds the same in 32 of all 456 telecom runs, and
the benchmark passed 22 of them.

**Six of the nine failed retail runs it missed cannot be seen from the conversation.** The customer is played by
a model with a hidden script. In four, the customer asked for or agreed to something other than the script.
In one, it made up a ZIP code. In one, the benchmark looked for the text "64GB" and the agent wrote "64 GB".
Two are real misses: the agent saw the wrong address on a second order and did not say so, and it
told a customer which of two orders was older with nothing to go on. One we could not decide.

So κ against a benchmark is not a judge's error rate. Read the disagreements before you blame either side.

### Can free rules pick what the judge reads?

Lab #3's rules did no better than random, so we tried to improve them. On the 656 runs we had already read, 21
simple measures were compared. Errors, retries, apologies and hand-offs said close to nothing. The length of a
run and its number of tool calls said a little, so the new version ranks by both. Then it ran once over all
912 runs of the two new sets.

| Failures found, minus random | 5% of runs | 10% of runs | 20% of runs |
| --- | --- | --- | --- |
| Lab #3's rules | +1.2 points [−1.1, +3.4] | +2.1 [−1.0, +5.4] | +2.0 [−2.1, +6.2] |
| Improved rules | +1.1 points [−1.4, +3.5] | +2.1 [−1.1, +5.4] | +0.4 [−4.1, +5.0] |

We had written down the condition for keeping them: at 10%, an interval above zero. It is not, so
`--screen rules` is gone (D81). Their signals still reach the small model as hints. An agent that fails
politely looks, from the outside, like one that succeeds. Something has to read the run.

### How it was run

| | |
| --- | --- |
| Data | tau2-bench v1.0.1, commit `fc0055d` (MIT). Neither file had been read before; only their structure was checked first |
| Runs judged | one per task, picked by a hash. The rules looked at all 912 |
| Rubric check | the outcome rubric was tried on 40 airline runs from Lab #3 (κ 0.83, against 0.75 for the old one) and not edited after |
| Judge | `claude-fable-5-2` through `claude -p`, `--evidence trace`. It saw no label |
| Calls | 382 judge calls on a subscription seat. The 342 on the new runs cost about $72 at list price |
| Plan | written before the first call: sets, main result, bar, the condition for keeping the rules |

**Deviations.** The first rules pass on each set had also judged one run, so both were repeated under a
rubric no run had been judged by. Together the rules passes made ten `haiku` judge calls, whose verdicts were not used.

**What this does not show.** One judge, one benchmark, simulated customers. The telecom set fails 64% of
the time, which is far from normal traffic. No small-model screen was run here, so Lab #3's result for it
has not been repeated.

### What the Lab found in LightTrack itself

- **A stopped cycle lost every verdict it had paid for**, because `score-traces` stored them after the last
  call. Fixed: each is stored when it arrives.
- **Our own tests could write to the wrong git repository** when run from a git hook. It happened on this
  machine while v0.0.14 was being prepared, and nothing wrong was pushed. Fixed in that release.

## Lab #3: which agent runs should the judge read? (2026-12-28)

**Finding: a small model that reads every run first finds two and a half times as many failures as
random sampling, for the same number of judge calls. The free rules we ship find no more than chance.
And our judge failed far more runs than the dataset does, mostly for broken policy that the dataset
does not check.**

An agent's run is long, and a good judge is expensive, so most teams judge a sample. Lab #3 asks how
the sample should be picked. The runs are 456 customer-service conversations by `gpt-4.1` from
[tau2-bench](https://github.com/sierra-research/tau2-bench) (retail, 114 tasks, 4 runs each). Each comes
with the benchmark's own programmatic verdict, which no screener or judge was shown. 118 failed (26%).

### Share of all failures found, by how many runs the judge may read

| How runs are picked | 5% of runs | 10% of runs | 20% of runs |
| --- | --- | --- | --- |
| *Best possible* | *19%* | *39%* | *77%* |
| Random | 5% [2, 9] | 10% [6, 15] | 20% [14, 26] |
| Newest first | 7% [3, 10] | 9% [5, 14] | 18% [13, 23] |
| Runs with errors first | 5% [2, 9] | 10% [6, 15] | 20% [14, 26] |
| Free rules (`--screen rules`) | 6% [3, 11] | 12% [7, 18] | 23% [17, 29] |
| **Small model (`--screen model:haiku`)** | **14%** [9, 19] | **25%** [18, 33] | **46%** [36, 55] |
| Rules, then the small model on the top half | 10% [6, 16] | 21% [15, 28] | 34% [27, 42] |

Brackets are 95% intervals that resample tasks, not runs, because four runs of one task are not
independent. Best possible is below 100% because there are more failures than places in the budget.

- **Small model against random at 10%: +15 points [+7, +24].** Against the rules: +13 [+5, +21].
- **Rules against random at 10%: +2 points [−5, +9].** No difference that we can see. Their ranking is a coin flip
  (AUC 0.52; the small model's is 0.71). "Runs with errors first" equals random because no span in this
  data recorded an error.
- **Putting the rules in front of the small model makes it worse**, because they throw away runs it would
  have picked. Let it read every run.
- **When failures are rare the gap grows.** With failures thinned to 18 in 356 runs (5%), judging 10%
  finds 38% of them against 10% at random (1,000 redraws; the middle 95% run from 22% to 56%).
- **It is cheap.** At list price, 456 screens cost $1.09, and one judge call cost about $0.20.

### Can the judge be trusted here? Not as an outcome check

On 100 runs picked at random, the judge (Claude Fable) caught 27 of the 28 failed runs, but it failed 49
runs in all, so 22 of its failures passed the dataset's check. κ is **0.54 [0.36, 0.69]**, under the 0.60 bar.

We read all 22. In at least 18 the judge says itself that the end result was right, and fails the run for
breaking the written policy on the way, most often "at most one tool call at a time". It is not
inventing that: a count with no model finds 318 of the 456 runs break that rule, and 222 of those passed.
The dataset checks the final database and what the customer was told, and nothing about the way there.

**This is a flaw in our rubric** (Lab #4 asks again without it). It asked for a right outcome *and* no broken rule, and we then compared it
with a label that is only about the outcome. So 0.54 mixes two questions, and we cannot say how well this
judge would do on outcomes alone. We did not rewrite the rubric and try again, because the test set was
to be read once. If your label and your rubric do not ask the same question, κ measures the gap between
the questions.

### Are the benchmark's own cases fair questions?

`lt-runner spec fairness` on the same 114 tasks, with `gpt-4.1-mini` as the target and
`claude-3-7-sonnet` as the stronger reference, 4 trials each, counts tau2 publishes:

| Verdict | Cases | Meaning |
| --- | --- | --- |
| fair | 36 | the stronger model passes, the target sometimes |
| too easy | 41 | the target passed all 4 |
| out of reach | 8 | the stronger model passes, the target never |
| suspect | 29 | the stronger model fails 2 or more of 4: broken, or beyond both |

**Four trials are too few to act on.** For 88% of these cases the command puts the chance that a rerun
changes the verdict above 30%. Read it as a list of cases to open, not as a finding about tau2.

### What we could not answer

We meant to compare the failure modes `failures propose` finds with modes named by people, on the 19
human-labelled records of [MAST-Data](https://huggingface.co/datasets/mcemri/MAST-Data). In the published
file those 19 records carry only 8 distinct label sets, identical across unrelated systems, so nothing can
be compared run by run. What the command produced from the 18 distinct traces: 17 went wrong, 10 modes, and
the last new one came from trace 15, so its list was still growing. Whether the modes are *right* is not shown.

### How it was run

| | |
| --- | --- |
| Data | tau2-bench v1.0.1, commit `fc0055d` (MIT). Only the 200 airline runs were used while building; the retail runs were read once, after everything was fixed |
| Development result | Small model AUC 0.86 on airline and 0.71 on retail: expect it to vary by domain. Nothing was changed because of either |
| Removed before import | the verdict, reason for ending, cost, seed and trial number. Trace ids are hashes |
| Evidence | the whole run, `--evidence trace`: the policy, every message, every tool call and result |
| Models | screen `claude-haiku-5-5`, judge `claude-fable-5-2`, both through `claude -p`; the agent under test is from another vendor |
| Calls | 648 screens and 191 judge calls over both sets, and 21 for the failure modes, on a subscription seat; about $44 at list price |
| Plan | written before the first model call: arms, budgets, thinning, intervals |

**Deviations.** One row the script prints, "longest run", was not in the plan and is not above (11% at 10%).
"Rules, then small model" is computed from the same screens as the small model and was told which
rules fired, so it is not a separate run. The rules pass ran on a copy of the database, and one judge
call was spent there.

**What this does not show.** One dataset, one agent model, simulated customers. Your failures may be
easier or harder to see. This is also not a replication of Applied Compute's monitoring work, which
gave us the idea: theirs reads a model's activations, and this reads text.

### What the Lab found in LightTrack itself

- **A Claude judge had tools.** Every `claude -p` judge call loaded the user's tools and MCP servers while
  reading an untrusted transcript, at about 48,000 tokens a call instead of 17,000. Fixed (D80).
- **A stopped screening pass lost every answer it had paid for**, because it stored them at the end. Fixed: each
  is stored when it arrives.
- **`failures propose` could report "nothing went wrong"** when the model had noted failures and then failed to group
  them, and it kept that answer. Fixed.
- **Open:** `--plan` cannot price the seat aliases `haiku` and `fable`, so it prints tokens and no dollars.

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

Lab #3, from the committed recording (no model, no network), and live:

```bash
python scripts/lab/screen_stats.py         # every table above
lt-runner spec fairness --from-trials cases/trace-screening/fairness-trials.jsonl \
  --trials 4 --target-band 1-3 --reference-min 3

export LIGHTTRACK_MAX_TS_SKEW_PAST_SECS=100000000   # for the API: the runs are from 2025
python scripts/lab/trace_lab.py load gpt-4.1-2025-04-14_retail_default.json lab3 truth.json
lt-runner score-traces --project <id> --rubric "$(cat cases/trace-screening/rubric.txt)" --judge fable \
  --evidence trace --screen model:haiku --budget 150 --random-share 0.6667 --limit 500 --settle-secs 0 --once
# the rules pass needs v0.0.14, the last release with it. It runs on a copy of the database, before any
# run there is judged:
lt-runner --base <copy> score-traces ... --screen rules --budget 1
python scripts/lab/trace_lab.py export truth.json recording.json --rules-api <copy>
```

Lab #4, the same way. The rules table needs the screens of two versions that are not in a release, so live it
gives the judge's half only:

```bash
python scripts/lab/outcome_stats.py        # every table of Lab #4, about 15 seconds
python scripts/lab/trace_lab.py load o4-mini-2025-04-16_retail_default_gpt-4.1-2025-04-14_4trials.json lab4 truth.json --one-per-task
lt-runner score-traces --project <id> --rubric "$(cat cases/trace-screening/rubric-outcome.txt)" \
  --judge fable --evidence trace --limit 200 --settle-secs 0 --once
```

The procedure, ports and environment are in `scripts/lab/run_lab.py`'s docstring. The schemas are
in [`cases/README.md`](../cases/README.md).

## Cadence

A Lab run follows each release and each notable model launch, at most monthly. Each run replaces
the recording `lt demo` bundles and adds a dated section here. The Judge Card trend is published
whatever it shows.
