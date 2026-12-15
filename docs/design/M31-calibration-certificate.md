# M31 — The calibration certificate: a judge verdict a person earned, and a gate that says what it could see

Size XL · track `calibration` (2026-12-14) · contexts: judge-calibration, benchmark-runner,
ci-gate, store-sqlite, store-postgres, viewer · depends on M11 (label ledger and judge trust)

## Problem

The gate refuses to fail a build on an unproven judge (exit 4), and proving one is a job nobody
finishes. Measured on the recorded `cases/issue-triage/lab1` run (144 cells, 36 issues × 4 targets, judge
`anthropic/claude-fable-5-2`):

1. **Labels cannot reach benchmark cells.** Pairing accepts only event subjects
   (`crates/core/src/calibration_pairs.rs`), and a compare cell has no `event_id`. The cells the gate
   judges are the ones a person cannot calibrate against.
2. **The key the gate looks up is not the key verdicts are written under.** Verdicts and
   calibrations carry `provider/model`; the gate reads `bench.judge_model` verbatim
   (`crates/api/src/judges.rs`). A benchmark naming a bare model never finds its calibration.
3. **The caller picks the pass line.** `POST /v1/calibrations/compute` takes any `threshold`. On the
   fixture's overall verdict 0.8 (the rubric's own) gives κ 0.593 and 0.9 gives κ 0.697: a caller can
   earn `trusted` for a pass line the gate never uses.
4. **κ is printed without an interval.** Each issue contributes four correlated answers. Resampled by
   case the overall κ is 0.593 with a 95% interval near [0.36, 0.79]: the point clears nothing.
5. **A pass rate is the judge's, not a person's.** Judged 0.750 / 0.833 / 0.889 / 0.806 across the
   four targets; a person scored the same cells 0.583 / 0.667 / 0.806 / 0.722.
6. **A `passed` gate does not say what it could have seen.** With 36 cases and a paired sd of 0.226
   the run detects a drop of 10.6 pts at 80% power; a 5 pt regression passes unnoticed.
7. **The previous run is "comparable" whatever judged it.** `previous_run` matches mode, target and
   dataset version; a baseline scored by another judge or rubric pairs silently.

## Design

Four features, eleven milestones (K1 to K11), each a commit that passes the hard gates.

1. **Gate Budget** (K1, K2, K9, K10). `crates/core/src/stats/power.rs`: the minimum detectable drop
   of a paired test at the α the verdict used and 80% power, and the case count that would detect 5
   and 3 pts. Written as `significance.power` on the run report, copied to `targets[].power` in the
   gate report, and stated in one sentence under the PR comment's table. The run report records
   `judge` and `rubric_id`; `previous_run` skips a run whose recorded instrument differs.
   `lt-runner bench --plan` prints planned calls, cost and the predicted detectable drop without
   calling a provider. The cost guard counts seat calls and paid calls apart.
2. **Label Sprint** (K3 to K6). `canonical_judge_key`; an overall compute is bound to the rubric's
   threshold; `pair()` accepts score subjects; `kappa_interval.rs` resamples by case (seeded, no
   clock); `label_sessions` holds a fixed, stratified, blind queue the server samples;
   `lt labels sprint` is a line-mode loop over it. A trusted record needs the whole queue answered;
   a queue that can no longer reach the bar stops early and records `untrusted`.
3. **Corrected verdicts** (K7). `stats/corrected.rs`: judged pass rate plus the stratified mean of
   (human − judge) on the labelled cells, with a finite-population variance, computed on read by
   `GET /v1/benchmarks/{id}/corrected`. No write to a run, no exit-code change.
4. **Judge Forge** (K8, K11). A hash split of the labelled pairs by case (no seed, no reroll);
   threshold candidates scored on the train half; one unseal of the other half; `--accept` creates a
   rubric version through the existing path. Forge never writes a calibration.

Store: three tables (`label_sessions`, `label_splits`, `judge_trials`), `labels.session_id`,
`calibrations.kappa_lo/kappa_hi/session_id`. SQLite and Postgres implement both new surfaces;
Firestore refuses them (`StoreError::Unsupported`, 501) and round-trips the new nullable fields.

## Out of scope

Proof Pack (a portable signed record). A `provisional` trust variant. `gate::decide` and exit codes.
A labelling page in the viewer (D29 keeps `/ui/` read-only). Production events as sprint sources.
Dimension thresholds. Transported correction and the PR-comment corrected column. Holm correction.

## Gates

`cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
`cargo test --workspace`; SQLite conformance, `parity_doc` and `schema_doc` when the store changes;
`cargo test -p lighttrack-engine judge::tests::corpus` for K3; `bash ci/gate/selftest.sh` for K1.

## Evaluation

Golden numbers, all recomputed from the fixture and pinned by tests:

| Check | Value |
|---|---|
| κ, dimension `triage_correct` at 0.5 | 0.5719 (98/21/2/23) |
| κ, overall at 0.8 | 0.5934 (98/20/2/24) |
| κ interval by case, overall | lo in [0.33, 0.39], hi in [0.76, 0.82] |
| κ by threshold, overall | 0.5 → 0.537, 0.7 → 0.581, 0.75 → 0.609, 0.85 → 0.677, 0.9 → 0.697, 0.95 → 0.611 |
| judged → corrected pass rate | haiku 0.750 → 0.583, sonnet 0.833 → 0.667, opus 0.889 → 0.806, gpt-5.6-sol 0.806 → 0.722 |
| detectable drop, opus minus haiku, n 36 | 0.1056; 161 cases for 5 pts; 447 for 3 pts |

The fixture's "human" is a rule (the answer's `kind` and `sig` match the maintainers' labels), not a
person at a prompt: good for golden numbers, not evidence about labelling speed.
