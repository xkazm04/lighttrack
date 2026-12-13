#!/usr/bin/env bash
# Step 4 of the eval-gate Action: turn the runner's exit code into this step's result.
#
#   0 passed     -> success
#   3 regressed  -> error annotation, fail
#   4 unverified -> warning + success under on-unverified=warn, error + fail under =fail
#   anything else (1 = the gate errored) -> error annotation, fail: an errored gate is never green
#
# The sentence in the annotation is the runner's own `decision.reason`, restated, never re-derived.
#
# Env: GATE_CODE, INPUT_ON_UNVERIFIED, REPORT.
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=ci/gate/lib.sh
. "$here/lib.sh"

code=${GATE_CODE:-1}
policy=${INPUT_ON_UNVERIFIED:-warn}
reason=$(lt_escape "$(lt_report_reason "${REPORT:-}")")
title="title=LightTrack eval gate"

case "$policy" in
  warn | fail) ;;
  *)
    echo "::error $title::on-unverified must be 'warn' or 'fail' (got '$policy')"
    exit 1
    ;;
esac

case "$code" in
  0)
    echo "LightTrack eval gate: passed${reason:+: $reason}"
    exit 0
    ;;
  3)
    echo "::error $title::regressed${reason:+: $reason}"
    exit 1
    ;;
  4)
    if [ "$policy" = fail ]; then
      echo "::error $title::unverified (on-unverified: fail)${reason:+: $reason}"
      exit 1
    fi
    echo "::warning $title::unverified (not a pass)${reason:+: $reason}"
    exit 0
    ;;
  *)
    echo "::error $title::the gate errored (exit $code) and reached no verdict; see the gate step's log"
    exit 1
    ;;
esac
