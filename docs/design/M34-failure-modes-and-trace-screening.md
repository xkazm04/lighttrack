# M34 — Failure modes, screened trace judging, fair cases

Size L · track `ac2-inspired-eval` (2026-12-28) · contexts: scoring engine, store, ingest API, MCP,
benchmark runner.

## Problem

LightTrack judged the first and last message of an agent's run and called it a verdict on the run. The
judge is the expensive part, so users sampled at random, and random sampling finds rare failures
rarely. What it found was a pass or a fail, with nothing that says *how* runs go wrong or whether that
is changing. And a benchmark case that every model passes, or none can, was counted like any other.

The shape is inspired by what Applied Compute has published about its own evaluation work: a cheap
detector over all traffic with a costly reader behind it, a list of failure modes learned from the
traces, and training tasks kept only when they are neither trivial nor impossible. It is not a
replication. Their detectors read a model's activations; this reads text, because text is what
LightTrack has.

## Design

1. **The whole trace as evidence.** `core::trace_transcript` writes a run out as text, each message once,
   shortened with visible marks. A verdict's `coverage.evidence` says whether it read the root exchange or the
   whole trace, and staleness compares like with like.
2. **Screen, then judge.** `score-traces --screen model:<spec> --budget N`. Every settled trace gets a
   suspicion; the judge reads at most N of them: a random slice, then errors if asked for, then the most
   suspicious. How each was admitted is stored. (v0.0.14 also had a free `rules` screener; see D81.)
3. **A list of failure modes.** `failures propose` reads traces with no list in hand, names what goes wrong and
   posts a draft. Somebody freezes it. `failures tag` marks traces under the frozen list. The summary
   counts them, and estimates a share of traffic only from traces picked at random.
4. **Is a case a fair question?** `spec fairness` runs each case several times on your model and on a stronger
   one: fair, too easy, out of reach, suspect, or unmeasured. It reports and changes nothing.

| Part | Lives in |
|---|---|
| Types, validation, transcript, rules, admission, fairness | `core`: `failure_modes*`, `trace_screen`, `trace_transcript`, `screening`, `case_fairness` |
| Rows and queries (SQLite, Postgres; Firestore refuses) | `store`: the `FailureModes` surface |
| Routes | `api`: `failure_taxonomies`, `trace_tags`, `failure_modes_summary` |
| Model calls | `runner`: `score_traces`, `failures`, `spec/fairness` |
| Agents | `mcp`: four read tools, two write tools that only full-write mode lists |

## Decisions

`D74..D80` in `docs/DECISIONS.md`. User docs: [`TRACE_JUDGING.md`](../TRACE_JUDGING.md),
[`FAILURE_MODES.md`](../FAILURE_MODES.md), and `spec fairness` in
[`BENCHMARK_FRAMEWORK.md`](../BENCHMARK_FRAMEWORK.md). How well it works: Lab #3 in [`LAB.md`](../LAB.md).

## Not in it

- Choosing which model should answer a request from this evidence. Offered, not chosen.
- Dropping or regrading benchmark cases automatically. A grade derived from pass rates and then used to
  explain pass rates is circular.
- Turning on text capture in an application. A trace without text cannot be read, and the commands say so.
