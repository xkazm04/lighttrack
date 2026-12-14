# Eval gate example: fail a pull request that makes your LLM feature worse

A working, zero-cost example of the LightTrack GitHub Action. The "service" is a tiny support-ticket
router (`service.py`, stdlib Python) behind one HTTP endpoint; the spec (`lighttrack.yml`) checks
its answers against 8 cases (`cases.jsonl`) with two deterministic rubric dimensions: the output is
valid JSON, and `/answer` names the right queue. There is no judge model, so there is no API key and
no per-run cost.

Swap the `http:` target for your own endpoint, or for a `provider`/`model` target with a system
prompt, and the same workflow gates your real feature.

## 1. Record a baseline (once, locally)

The gate compares each pull request to a committed baseline with a paired test, case by case. Record
one from the good build:

```sh
# terminal 1: your service, as it is on main
python examples/eval-gate/service.py

# terminal 2: a throwaway local LightTrack API (loopback, dev mode, scratch DB)
LIGHTTRACK_BIND=127.0.0.1:8787 LIGHTTRACK_DB=/tmp/lt-baseline.db lighttrack-api

# terminal 3: run the spec and write the baseline
lt-runner --base http://127.0.0.1:8787 bench --spec examples/eval-gate/lighttrack.yml \
  --write-baseline .lighttrack/baseline.json
git add .lighttrack/baseline.json
```

The baseline file is tied to the spec: it carries a digest of the rubric, targets (with prompt
text), cases and judge. Change any of those and the old baseline is reported as recorded for a
different spec and is not used, so the verdict is `unverified` until you record a new one with the
same command.

## 2. Add the workflow

`.github/workflows/eval-gate.yml`:

```yaml
name: eval gate
on: pull_request

permissions:
  contents: read
  pull-requests: write # the sticky verdict comment

jobs:
  gate:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4

      # Start the thing under test. Here, the example router; in your repo, your service.
      - name: Start the service
        run: |
          python examples/eval-gate/service.py &
          for i in $(seq 1 20); do
            curl -s -o /dev/null http://127.0.0.1:8765/ && break
            sleep 0.5
          done

      - uses: xkazm04/lighttrack@v0.0.11
        with:
          spec: examples/eval-gate/lighttrack.yml
          baseline: .lighttrack/baseline.json
        # Provider keys are passed as env, never as inputs. This example needs none; a spec with a
        # model target or an `llm` rubric dimension does:
        # env:
        #   ANTHROPIC_API_KEY: ${{ secrets.ANTHROPIC_API_KEY }}
        #   OPENAI_API_KEY: ${{ secrets.OPENAI_API_KEY }}
```

With no `server` input the Action boots a throwaway LightTrack API on a loopback port for this job
only, seeds it with your baseline, runs the spec and tears it down. Point `server`/`key` at your own
LightTrack deployment to keep the history there instead (a remote server only accepts `https`
targets reachable as a public service).

## 3. What the pull request sees

| gate result | exit | job | comment |
|---|---|---|---|
| no significant drop vs the baseline | 0 | green | ✅ PASSED |
| significant paired drop (or below `baseline_score`) | 3 | red | ❌ REGRESSED |
| no usable baseline, partial run, untrusted judge | 4 | yellow warning (`on-unverified: warn`) or red (`fail`) | ⚠️ UNVERIFIED |
| the gate itself failed (bad spec, unreachable target) | 1 | red | ⚠️ ERRORED |

Unverified is never shown as a pass. The full report is in the job summary on every run, and as the
`report` output (`lighttrack-gate-report/1` JSON) for later steps.

Try the regression: run the service as `SUPPORT_BOT_MODE=bad python examples/eval-gate/service.py`
(a "refactor" that lost the billing and account rules) and the gate fails with ❌ REGRESSED.

## Inputs

| input | default | |
|---|---|---|
| `spec` | (required) | the spec file |
| `baseline` | `.lighttrack/baseline.json` | committed baseline; missing means unverified unless the spec sets `baseline_score` |
| `server`, `key` | empty | a remote LightTrack API instead of the ephemeral one |
| `version` | the action's tag, else latest | release to install (verified against the release's `SHA256SUMS`) |
| `bin-dir` | empty | use binaries you built instead of downloading |
| `judge` | empty | judge override for `llm`/`grounding` dimensions |
| `on-unverified` | `warn` | `fail` to make an unverified verdict fail the job |
| `comment` | `true` | sticky PR comment; fork PRs get a warning instead (read-only token) |

Outputs: `verdict`, `code`, `report`, `comment-url`.
