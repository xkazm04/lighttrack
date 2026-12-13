# The LightTrack Lab

The Lab is LightTrack measuring a public, renewable LLM task with its own tooling, and publishing
the numbers, including the ones that are unflattering to its judge. `lt demo` replays the latest
recorded run, so anyone can see these exact figures recomputed by their own server in about 15
seconds.

## Lab #1: kubernetes issue triage (2026-12-13)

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
| Items | 36 closed issues, none updated in the 30 days before selection, no kind above 50% ([`case.json`](../cases/issue-triage/case.json)) |
| Input | `Title: {title}\n\n{body}`, body cut to 4000 characters **after** removing prow command lines (`/kind bug`, `/sig node`, `/assign` …), which would otherwise hand the model its answer in 25 of the 36 bodies |
| Rubric | `wellformed` (JSON, deterministic, weight 1) · `kind` (exact match, deterministic, weight 2) · `triage_correct` (LLM judge, weight 2) · pass at 0.8 · **no floors**, so the judge sees every case ([`rubric.json`](../cases/issue-triage/rubric.json)) |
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
lt demo            # matrix + Judge Card, κ recomputed by your server
```

Re-run the whole Lab live (needs authenticated `claude` and `codex` CLIs; seat-metered):

```bash
python scripts/lab/select_issues.py        # only to draw a NEW item set; Lab #1's is case.json
python scripts/lab/run_lab.py --smoke      # 2 issues x 2 targets, end to end
python scripts/lab/run_lab.py --split      # one benchmark per target
python scripts/lab/export_recording.py     # -> cases/issue-triage/recording.json
python scripts/lab/lab_stats.py            # the tables above
```

The procedure, ports and environment are in `scripts/lab/run_lab.py`'s docstring. The schemas are
in [`cases/README.md`](../cases/README.md).

## Cadence

A Lab run follows each release and each notable model launch, at most monthly. Each run replaces
the recording `lt demo` bundles and adds a dated section here. The Judge Card trend is published
whatever it shows.
