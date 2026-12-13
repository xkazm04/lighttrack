#!/usr/bin/env bash
# Step 2 of the eval-gate Action: run the gate and record what it decided.
#
# Never fails the step itself: the exit code is captured and published as outputs, so the summary
# and the PR comment are written whatever the verdict, and decide.sh turns the code into the step's
# result afterwards. `lt-runner` writes its reports before it exits on every gate outcome; when it
# could not even get that far (bad spec, server down), this writes an error report in their place —
# a stale or absent comment must never be mistaken for the current verdict.
#
# Env: INPUT_SPEC, INPUT_BASELINE, INPUT_SERVER, INPUT_KEY, INPUT_JUDGE, LT_BIN_DIR, RUNNER_TEMP,
#      GITHUB_OUTPUT. Provider credentials (ANTHROPIC_API_KEY, …) pass straight through.
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=ci/gate/lib.sh
. "$here/lib.sh"

out_dir="${RUNNER_TEMP:?RUNNER_TEMP is not set}/lighttrack"
report="$out_dir/lt-report.json"
report_md="$out_dir/lt-report.md"
mkdir -p "$out_dir"
rm -f "$report" "$report_md"

finish() {
  local code=$1 why=${2:-}
  # Only 0/3/4 are decisions; any other exit is an error. The runner's own report is kept only when
  # it says so itself (a run that judged nothing writes decision.code 1 with its reason); otherwise a
  # half-written report is replaced.
  if [ ! -f "$report_md" ] || { ! [[ $code =~ ^(0|3|4)$ ]] && ! lt_report_says_error "$report"; }; then
    {
      echo "<!-- lighttrack-eval-gate:$(lt_spec_name "${INPUT_SPEC:-}") -->"
      echo "## ⚠️ ERRORED — LightTrack eval gate"
      echo
      echo "The gate did not produce a verdict (exit $code)${why:+: $why}. See the step log."
    } >"$report_md"
  fi
  lt_out code "$code"
  lt_out verdict "$(lt_verdict_of "$code")"
  [ -f "$report" ] && lt_out report "$report"
  lt_out report-md "$report_md"
  echo "gate exit code: $code ($(lt_verdict_of "$code"))"
  exit 0
}

[ -n "${INPUT_SPEC:-}" ] || finish 1 "no \`spec\` input was given"
[ -f "$INPUT_SPEC" ] || finish 1 "spec file '$INPUT_SPEC' does not exist"
runner="${LT_BIN_DIR:?LT_BIN_DIR is not set}/lt-runner$(lt_exe)"

if [ -n "${INPUT_SERVER:-}" ]; then
  base=$INPUT_SERVER
  if [ -n "${INPUT_KEY:-}" ]; then
    echo "::add-mask::$INPUT_KEY"
    export LIGHTTRACK_KEY=$INPUT_KEY
  fi
else
  # A key from the caller's environment means nothing to a server booted a second ago.
  unset LIGHTTRACK_KEY
  trap '"$here/server.sh" stop' EXIT
  base=$("$here/server.sh" start) || finish 1 "the ephemeral LightTrack API did not start"
fi

baseline=${INPUT_BASELINE:-.lighttrack/baseline.json}
if [ ! -f "$baseline" ]; then
  echo "::notice::baseline file '$baseline' not found; the runner judges this run without it" \
    "(record one with \`lt-runner bench --spec … --write-baseline $baseline\`)."
fi

args=(--base "$base")
[ -n "${INPUT_JUDGE:-}" ] && args+=(--model "$INPUT_JUDGE")
args+=(bench --spec "$INPUT_SPEC" --gate --baseline "$baseline"
  --report "$report" --report-md "$report_md")

echo "lt-runner ${args[*]}"
"$runner" "${args[@]}"
finish $?
