#!/usr/bin/env bash
# The ephemeral LightTrack API the gate runs against when the caller names no `server`.
#
#   server.sh start   -> boots lighttrack-api on a free loopback port, prints its base URL
#   server.sh stop    -> stops it (idempotent; safe in an always-run cleanup)
#
# Loopback-only and dev-mode on purpose: it lives for one job, holds a throwaway SQLite file in
# RUNNER_TEMP, and is reachable from nothing but this runner. The caller's own LIGHTTRACK_* store
# and auth settings are stripped from its environment — a CI step that happens to carry a
# production LIGHTTRACK_DATABASE_URL must never point the ephemeral API at production.
#
# Env: LT_BIN_DIR, RUNNER_TEMP; LT_EPHEMERAL_PORT pins the port (local testing) instead of a
#      random one.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=ci/gate/lib.sh
. "$here/lib.sh"

state_dir="${RUNNER_TEMP:?RUNNER_TEMP is not set}/lighttrack/server"
pidfile="$state_dir/pid"

start() {
  local api
  api="${LT_BIN_DIR:?LT_BIN_DIR is not set}/lighttrack-api$(lt_exe)"
  [ -x "$api" ] || {
    echo "::error::no lighttrack-api$(lt_exe) in $LT_BIN_DIR to boot an ephemeral server" >&2
    return 1
  }
  mkdir -p "$state_dir"
  local attempt port pid base _
  for attempt in 1 2 3 4 5; do
    # A random high port, retried if taken: no helper process needed to find a free one, and a
    # port lost to a race just shows up as a server that exited before it was healthy.
    port=${LT_EPHEMERAL_PORT:-$((20000 + (RANDOM * 32768 + RANDOM) % 40000))}
    rm -f "$state_dir/api.db"*
    env -u LIGHTTRACK_DATABASE_URL -u LIGHTTRACK_ADMIN_KEY -u LIGHTTRACK_AUTH_MODE \
      -u LIGHTTRACK_ALLOW_UNAUTHENTICATED \
      LIGHTTRACK_BIND="127.0.0.1:$port" LIGHTTRACK_DB="$state_dir/api.db" \
      "$api" >"$state_dir/api.log" 2>&1 &
    pid=$!
    {
      echo "$pid"
      # Git Bash: the native API is a child of the `env` stub, so stop kills that Windows tree.
      cat "/proc/$pid/winpid" 2>/dev/null || true
    } >"$pidfile"
    base="http://127.0.0.1:$port"
    for _ in $(seq 1 60); do
      if curl -fsS -o /dev/null "$base/health/live" 2>/dev/null; then
        echo "ephemeral LightTrack API on $base (attempt $attempt)" >&2
        echo "$base"
        return 0
      fi
      kill -0 "$pid" 2>/dev/null || break
      sleep 0.5
    done
    echo "ephemeral API did not come up on port $port; log tail:" >&2
    tail -n 20 "$state_dir/api.log" >&2 || true
    stop
  done
  echo "::error::could not boot an ephemeral LightTrack API (5 attempts); see the log above" >&2
  return 1
}

stop() {
  [ -f "$pidfile" ] || return 0
  local pid winpid
  pid=$(sed -n 1p "$pidfile")
  winpid=$(sed -n 2p "$pidfile")
  if [ -n "$winpid" ] && command -v taskkill >/dev/null 2>&1; then
    taskkill //F //T //PID "$winpid" >/dev/null 2>&1 || true
  fi
  if [ -n "$pid" ]; then
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  fi
  rm -f "$pidfile"
}

case "${1:-}" in
  start) start ;;
  stop) stop ;;
  *)
    echo "usage: server.sh start|stop" >&2
    exit 2
    ;;
esac
