# Benchmarks as a CI gate

A LightTrack benchmark can gate a build: fail CI when the judged quality of a prompt/model
regresses against its recorded `baseline_score`. Two surfaces make this machine-consumable — an
exit-code contract on the runner, and a JSON gate endpoint on the API — plus an optional
completion webhook.

## The GitHub Action (recommended)

```yaml
# .github/workflows/eval-gate.yml
on: pull_request
permissions: { contents: read, pull-requests: write }   # write: the sticky PR comment
jobs:
  eval:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      # start the service under test here if your spec has an `http:` target
      - uses: xkazm04/lighttrack@v0.0.9
        with:
          spec: lighttrack.yml                  # the benchmark, committed in the repo
          baseline: .lighttrack/baseline.json   # the committed per-case baseline (default)
        env:
          ANTHROPIC_API_KEY: ${{ secrets.ANTHROPIC_API_KEY }}   # only if the rubric has an LLM dimension
```

With no `server` input the Action installs a checksum-verified release, boots a throwaway loopback
LightTrack on the runner, upserts the spec's benchmark, seeds the committed baseline so the **paired
per-case test** runs, and gates. Point `server`/`key` at your own deployment to keep history instead.
It always writes the job summary and keeps one comment per spec on the PR.

| Runner exit | Action result | PR comment |
| --- | --- | --- |
| 0 passed | success | ✅ PASSED |
| 3 regressed | fails | ❌ REGRESSED |
| 4 unverified (no comparable baseline, partial run, unused baseline, untrusted judge on a regression) | warning, success under `on-unverified: warn` (default); fails under `fail` | ⚠️ UNVERIFIED |
| 1 errored (spec error, no target judged a case) | fails | ⛔ ERRORED |

Unverified is never shown green. A spec is YAML (`name`, `rubric` or `rubric_file`, `targets` with
`provider`/`model`/`system_prompt[_file]` or `http`, `cases` or `cases_file`, optional `judge`,
`project`, `baseline_score`; unknown keys are errors). Record or refresh the baseline locally with
`lt-runner bench --spec lighttrack.yml --write-baseline .lighttrack/baseline.json` and commit it: a
pull request that changes quality on purpose shows the new baseline in its diff. A working, zero-cost
example is in [`examples/eval-gate/`](../examples/eval-gate/).

**Paired evidence gates on its own.** When a comparable previous run exists (the committed baseline,
or the server's history), a significant per-case drop is `regressed` and no significant drop is
`passed`, with or without a `baseline_score`. A `baseline_score` adds the absolute floor; either test
firing is `regressed`.

**Deterministic rubrics do not consult judge trust.** A rubric with no `llm`/`grounding` dimension
makes no model call, so its regression exits 3 whatever any judge's calibration says.

## Verdict vocabulary

Every finished run carries one honest status (see `BENCHMARK_FRAMEWORK.md`):

| status        | meaning                                                                 |
|---------------|-------------------------------------------------------------------------|
| `passed`      | a baseline exists and the run held (significance-aware; see below)      |
| `regressed`   | the run's ~95% confidence interval on the mean sits **below** baseline  |
| `no_baseline` | the benchmark has no `baseline_score` to gate against                   |

"Regressed" is **significance-aware**: with `n ≥ 2` cases the whole `mean ± 1.96·stderr` interval
must fall below the baseline, so a noisy 3-case run does not trip as easily as a 3000-case run. With
`n < 2` there is no stderr, so it falls back to a plain scalar compare and annotates the run report
(`caveats: ["scalar fallback, n=1"]`).

## 1. Runner exit codes — `lt-runner bench --gate`

Without `--gate`, `lt-runner bench` exits `0` on success as before. With `--gate` it maps the
run-level verdict to a process exit code:

| exit code | verdict       |
|-----------|---------------|
| `0`       | `passed` (the only status that exits 0) |
| `3`       | `regressed`   |
| `4`       | `no_baseline`, `partial`, `aborted`, `cancelled`, and any unknown or empty status |

Exit `4` means **unverified**: `no_baseline` has nothing to gate against; `partial` means the run
did not judge every case — it was halted by `--max-cost`, or at least one case got no verdict (the
judge call failed, its output was unparseable, or a gating dimension could not be measured), and a
mean over the rest says nothing about those; `aborted` is a run the cost pre-flight refused to
start; `cancelled` is a run an operator stopped. CI can treat "unverified" differently from a real
regression (e.g. warn instead of hard-fail).

A run is also `partial` when a target's **seat or quota ran out** part-way (track residue). The
cells it did not reach are `not_run` on the run report and on that target's entry in the gate
report: they are not failures, no score exists for them, and they are in no paired test — but the
run did not judge every case, so it is unverified and exits `4`, never `3`. The scorecard says
`Seat spent — <target> did not run <n> case(s)`. Re-run when the allowance resets. (A run in which
the seat was spent before any case was judged measured nothing and exits `1`, as any such run
does.) An `agent` target adds one more way to have no baseline: its run is keyed by a digest of its
config files, so the first gated run after an edit to one of them is `no_baseline` for that target
([HARNESS_BENCH.md](HARNESS_BENCH.md)).

A run is also `partial` when the spec names a case by recorded event (`source: { event, sha256 }`,
written by `lt-runner spec apply`) and the server the run talks to cannot supply it. The case does
not run, the report carries `unresolved: <n>` and names it under `caveats`, and the exit code is
`4`. The Action starts an empty server, so **a spec with mined, event-sourced cases is unverified
in the default Action**: gate it against the server that recorded the traffic, or apply the
proposal with `--inline`. Applying a proposal also changes the spec digest, so the first gated run
afterwards has no baseline and exits `4` (see "Mined cases" in
[BENCHMARK_FRAMEWORK.md](BENCHMARK_FRAMEWORK.md)).

### Targeted re-runs (`--cases`) are never a verdict

`lt-runner bench --benchmark <id> --cases 3,7 --gate` runs only cases 3 and 7 (1-based indexes, or
case ids where the cases carry them) and **always exits `4`**. It is the cheap second look at a red
gate: did those flips reproduce? It is not a way to clear one. The run is recorded `partial` with
`partial_reason: "cases"` and `cases_run: [3, 7]` on its report and on the gate report, and:

- `--write-baseline` is refused beside `--cases`, as are `--pairwise` and `--batch`;
- no later run is paired against it — the paired test of the next whole run uses the last whole
  run, and a baseline file is still seeded when the only history is targeted runs;
- the gate endpoint (section 2) skips it, so a red gate stays red and a green one stays green
  until a whole run says otherwise;
- the regression diff's default baseline skips it (`against=<run id>` may still name it).

Paired figures printed for a targeted run cover only the cases it ran and say so. `POST
/v1/benchmarks/:id/enqueue` takes the same list as `cases: [3, 7]` (indexes only); an operate key
may send it, with `max_cost_usd`. `--cases` cannot be used while a spec has unresolved
event-sourced cases, because the indexes would then count into a shorter list.

`--gate` also reads `judge_trust` from the benchmark's `/gate` endpoint (section 2). A `regressed`
verdict from a judge that is `untrusted` (failed its κ bar), `unknown` (never calibrated against a
human for this rubric), or not reported by the server exits `4`, not `3`, and prints why: the
regression is the judge's say-so, not a verified finding. A `passed` verdict from such a judge still
exits `0` but prints a `caveat:` line. A `trusted` judge changes nothing. In compare mode the exit code reflects the **aggregate** verdict
across all targets (`regressed` if any target regressed).

`judge_trust.trust` is measured against labels people entered. A judge measured only against
outcome-derived labels ([OUTCOMES.md](OUTCOMES.md)) reports that as `judge_trust.outcome_trust` and
is still `unknown` here, so its regression exits `4`. A server started with
`LIGHTTRACK_OUTCOME_TRUST=gate` lets that verdict stand in when no human-sourced calibration
exists: the gate then prints `gate: judge trust 'trusted (outcome)': measured against labels
derived by …`, the Markdown report says `trust: trusted (outcome)`, and the JSON report's `judge`
carries `label_source`. The exit-code rule itself is unchanged.

```bash
lt-runner bench --benchmark "$BENCHMARK_ID" --gate
```

## 1a. Replay exit codes — `lt-runner replay --gate`

A traffic replay ([REPLAY.md](REPLAY.md)) gates on the same contract. With `--gate`,
`lt-runner replay` exits `0` for `passed`, `3` for `regressed` and `4` for anything else
(`no_baseline` — fewer than two requests have a verdict on both arms; `partial` — `--max-cost`
stopped the candidate arm). Exit `1` means the replay did not run: nothing in the window was
eligible, no scorer applied, or the API refused a write. Without `--gate` it exits `0` once the
replay is recorded.

What the verdict was scored by decides how trust enters:

- **`scored_by: outcome_reference`** — both arms were compared with what an outcome recorded as the
  right answer. There is no judge, trust is `not_applicable`, and `regressed` exits `3` as stated.
- **`scored_by: judge`** — the trust rule of section 1 applies to the replay's own judge and rubric
  (`replay.judge.trust`): a `regressed` from an `untrusted`, `unknown` or unreadable judge exits
  `4` with the reason, and a `passed` prints a `caveat:` line.

The second scorer's reading (`replay.also`), when there is one, never reaches the exit code. Neither
does `aa_floor`: the self-disagreement floor is printed beside the delta and no margin is applied.

```bash
lt-runner replay --project "$PROJECT" --since 7d --name issue-triage \
  --candidate claude/sonnet@low --gate --report replay.json
```

A replay queued through `POST /v1/replays` (`mode: "queue"`) has no process to exit; the finished
job's `result.gate_exit_code` is the code `--gate` would have returned.

## 2. Gate endpoint — `GET /v1/benchmarks/:id/gate`

Returns the verdict of the **latest finished run that ran the whole case list** (a targeted
`--cases` re-run is skipped, whichever way it came out), without re-running anything:

```json
{ "status": "regressed", "run_id": "…", "mean": 0.5, "baseline": 0.8, "n": 30 }
```

`status` is one of `pass | regressed | no_baseline | no_runs | partial` (`no_runs` when no finished
run exists yet; `partial` for a cancelled, aborted or budget-halted run, which is unverified). Two
optional fields qualify it: `caveat` names the condition that turned a would-be `pass`/`regressed`
into `no_baseline` (unfrozen dataset, moved judge or rubric), and `judge_trust` reports whether the
judge has been checked against a human for this rubric. Useful for a dashboard badge or a pipeline step that reads the last recorded run
instead of running the benchmark itself.

## 2a. Promotion gate — `POST /v1/projects/:id/prompts/:name/promote`

Pointing a label at a version is refused (**409**) when the linked benchmark says the version is not
ready. Two questions, in this order:

1. **Did the run actually run this version?** A benchmark whose target matrix carries a
   `prompt_ref` naming this prompt produces runs that record `resolved_prompt_version` — written
   only by the code that fetched the registry content and handed it to the generator. Promotion is
   refused when that key is **absent** (the run generated from the target's stored `system_prompt`
   and never read the registry) or **differs** from the version being promoted (its score is
   evidence about other content). This runs before the score check, and applies even with no
   baseline set: a score means nothing until you know what was scored.
2. **Is the score good enough?** The latest run that scored *this* version must not have regressed —
   the runner's own significance-aware verdict, its 95% interval, and its completeness all count.
   A cancelled or budget-halted run never promotes, however good its partial mean looks.

A third check follows when the benchmark has a baseline: **can the run be compared with it?** The
same predicate `/gate` uses to answer `no_baseline` is applied to the run that backs the
promotion - an UNFROZEN dataset, or a judge/rubric that moved since the run was scored. `/gate`
reports that as the unverified lane; promotion has no such lane, so it refuses (**409**) with
`promotion blocked: baseline not comparable: ...` naming the mismatched condition.

`force: true` overrides all three, as before.

**Advisory for one release.** A benchmark whose targets carry **no** `prompt_ref` cannot resolve
anything, so requiring proof from it would break every gate that works today. Those promotions
succeed and the response carries a `warning` field saying the gate scored the target's stored
content rather than the version:

```json
{ "id": "…", "name": "support-reply", "labels": { "production": 4 },
  "warning": "promoted without a resolved-version check: the linked benchmark has no target with a `prompt_ref` …" }
```

Add a `prompt_ref` to the benchmark's targets to turn that caveat into a real gate. The setup order
is forced by what has to exist first: create the **prompt**, then the **benchmark** whose target
references it, then link them with `PUT /v1/projects/:id/prompts/:name` (`{"benchmark_id": "…"}`).

## 3. Completion webhook (optional)

Set `LIGHTTRACK_BENCH_WEBHOOK` (falls back to `LIGHTTRACK_ALERT_WEBHOOK`) and the API POSTs each
finished run, best-effort and off the request path, deduped per `(benchmark, status)` within the
alert cooldown:

```json
{ "event": "bench_run", "benchmark": "…", "run_id": "…", "status": "regressed",
  "mean": 0.5, "baseline": 0.8, "text": "LightTrack benchmark … finished: regressed (mean 0.500 vs baseline 0.800)" }
```

## GitHub Actions example without the Action (raw runner)

```yaml
name: quality-gate
on: [pull_request]
jobs:
  benchmark:
    runs-on: ubuntu-latest
    env:
      LIGHTTRACK_URL: ${{ secrets.LIGHTTRACK_URL }}
      LIGHTTRACK_KEY: ${{ secrets.LIGHTTRACK_KEY }}
    steps:
      - uses: actions/checkout@v4
      # Build or download lt-runner, then gate on the benchmark.
      - name: Run benchmark as a gate
        run: |
          lt-runner bench --benchmark "${{ vars.BENCHMARK_ID }}" --gate
          # exit 0 = passed, 3 = regressed (fails the job), 4 = no baseline.

      # Alternatively, gate on the latest recorded run without re-running the benchmark:
      - name: Check latest gate verdict
        run: |
          status=$(curl -fsS -H "authorization: Bearer $LIGHTTRACK_KEY" \
            "$LIGHTTRACK_URL/v1/benchmarks/${{ vars.BENCHMARK_ID }}/gate" | jq -r .status)
          echo "gate status: $status"
          [ "$status" = "regressed" ] && { echo "::error::benchmark regressed"; exit 1; } || true
```

To treat "no baseline" as a soft failure while still hard-failing on a regression, branch on the
exit code:

```bash
lt-runner bench --benchmark "$BENCHMARK_ID" --gate
code=$?
case $code in
  0) echo "passed" ;;
  3) echo "::error::regressed"; exit 1 ;;
  4) echo "::warning::no baseline — not gated"; exit 0 ;;
  *) echo "::error::runner error ($code)"; exit $code ;;
esac
```
