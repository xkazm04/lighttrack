# shellcheck shell=bash
# Shared helpers for the eval-gate Action's steps. Sourced, never executed.
#
# Pure functions where possible, so ci/gate/selftest.sh can exercise the platform mapping and the
# checksum check offline — the two places a wrong answer would install the wrong (or a tampered)
# binary without anyone noticing.

# The executable suffix on this machine. Git Bash on a Windows runner reports MINGW/MSYS.
lt_exe() {
  case "${RUNNER_OS:-$(uname -s)}" in
    Windows | MINGW* | MSYS* | CYGWIN*) printf '.exe' ;;
    *) printf '' ;;
  esac
}

# The release asset for a runner OS/arch pair (`runner.os` / `runner.arch` vocabulary), or a
# message on stderr and status 1 for a platform no release publishes.
lt_asset() {
  case "$1/$2" in
    Linux/X64) echo "lighttrack-x86_64-unknown-linux-gnu.tar.gz" ;;
    macOS/ARM64) echo "lighttrack-aarch64-apple-darwin.tar.gz" ;;
    macOS/X64) echo "lighttrack-x86_64-apple-darwin.tar.gz" ;;
    Windows/X64) echo "lighttrack-x86_64-pc-windows-msvc.zip" ;;
    *)
      echo "no LightTrack release is published for $1/$2 (published: Linux/X64, macOS/ARM64," \
        "macOS/X64, Windows/X64). Build the binaries yourself and pass them with the" \
        "\`bin-dir\` input." >&2
      return 1
      ;;
  esac
}

# Lowercase sha256 hex of a file (sha256sum on Linux/Windows, shasum on macOS).
lt_sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d' ' -f1
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | cut -d' ' -f1
  else
    echo "neither sha256sum nor shasum is available to verify the download" >&2
    return 2
  fi
}

# Check FILE against ASSET's line in a `sha256sum`-format SUMS file.
# 0 = matches; 1 = mismatch; 2 = the asset is not listed (or no hashing tool). Fail closed on 2.
lt_verify_sum() {
  local sums=$1 asset=$2 file=$3 want got
  # `<hex>  <name>` (text mode) or `<hex> *<name>` (binary mode); CRLF tolerated.
  want=$(tr -d '\r' <"$sums" | awk -v a="$asset" '$2 == a || $2 == "*" a { print tolower($1); exit }')
  [ -n "$want" ] || return 2
  got=$(lt_sha256 "$file") || return 2
  [ "$got" = "$want" ]
}

# Append `key=value` to the step's outputs, when there is a step (locally there may be none).
lt_out() {
  if [ -n "${GITHUB_OUTPUT:-}" ]; then
    printf '%s=%s\n' "$1" "$2" >>"$GITHUB_OUTPUT"
  fi
}

# A path in the form the host OS's own tools expect (GITHUB_PATH on Windows wants `D:\…`).
lt_native_path() {
  if command -v cygpath >/dev/null 2>&1; then cygpath -w "$1"; else printf '%s' "$1"; fi
}

# Workflow-command message escaping (%, CR, LF), so a reason cannot end an annotation early.
lt_escape() {
  local s=${1//\%/%25}
  s=${s//$'\r'/%0D}
  printf '%s' "${s//$'\n'/%0A}"
}

# The gate report's one-sentence decision reason, or nothing. jq when the runner has it; the
# fallback reads the runner's pretty-printed JSON, where `"reason"` first appears in `decision`.
lt_report_reason() {
  [ -f "$1" ] || return 0
  if command -v jq >/dev/null 2>&1; then
    jq -r '.decision.reason // empty' "$1" 2>/dev/null
  else
    sed -n 's/^ *"reason": "\(.*\)",\{0,1\}$/\1/p' "$1" | head -n 1
  fi
}

# The verdict word for a gate exit code — the runner's own mapping, never a stronger one: only 0 is
# `passed`, and an errored gate (1, or anything unknown) is `unverified`, never green.
lt_verdict_of() {
  case "$1" in
    0) echo passed ;;
    3) echo regressed ;;
    4) echo unverified ;;
    *) echo errored ;;
  esac
}

# The spec's top-level `name:` (for the comment marker when the runner produced no report).
# `--` would close an HTML comment early, so it is folded the way the runner folds it.
lt_spec_name() {
  local f=${1:-} n=""
  [ -f "$f" ] && n=$(sed -n 's/^name:[[:space:]]*//p' "$f" | head -n 1 | tr -d '\r"'"'"'')
  n=${n%%#*}
  n=$(printf '%s' "${n:-gate}" | sed 's/[[:space:]]*$//; s/--/-/g')
  printf '%s' "$n"
}

# Whether a JSON report says the runner itself decided "error" (decision.code 1).
lt_report_says_error() {
  [ -f "${1:-}" ] && grep -Eq '"code":[[:space:]]*1[,}[:space:]]' "$1"
}
