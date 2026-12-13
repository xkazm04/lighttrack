#!/usr/bin/env bash
# Offline self-test of the parts of the eval-gate Action that decide what gets installed and what
# a code means: the platform -> asset mapping, the checksum check (good, tampered, unlisted, no
# SHA256SUMS at all), and the exit-code mapping. No network, no GitHub, no LightTrack build needed.
#
#   bash ci/gate/selftest.sh
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=ci/gate/lib.sh
. "$here/lib.sh"

fails=0
check() { # check <description> <expected> <actual>
  if [ "$2" = "$3" ]; then
    echo "ok   - $1"
  else
    echo "FAIL - $1: expected '$2', got '$3'"
    fails=$((fails + 1))
  fi
}

check "linux x64" lighttrack-x86_64-unknown-linux-gnu.tar.gz "$(lt_asset Linux X64)"
check "macos arm64" lighttrack-aarch64-apple-darwin.tar.gz "$(lt_asset macOS ARM64)"
check "macos x64" lighttrack-x86_64-apple-darwin.tar.gz "$(lt_asset macOS X64)"
check "windows x64" lighttrack-x86_64-pc-windows-msvc.zip "$(lt_asset Windows X64)"
check "linux arm64 unsupported" 1 "$(lt_asset Linux ARM64 2>/dev/null; echo $?)"
check "verdict 0" passed "$(lt_verdict_of 0)"
check "verdict 3" regressed "$(lt_verdict_of 3)"
check "verdict 4" unverified "$(lt_verdict_of 4)"
check "verdict 1 is never green" errored "$(lt_verdict_of 1)"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
asset=$(lt_asset Linux X64)
rel="$work/release/download/v9.9.9"
mkdir -p "$rel" "$work/payload"
printf '#!/bin/sh\necho "lt-runner 9.9.9"\n' >"$work/payload/lt-runner"
chmod +x "$work/payload/lt-runner"
tar -czf "$rel/$asset" -C "$work/payload" lt-runner
(cd "$rel" && lt_sha256 "$asset" | sed "s/\$/  $asset/" >SHA256SUMS)

# curl wants file:///C:/... on Windows and file:///tmp/... elsewhere.
if command -v cygpath >/dev/null 2>&1; then
  release_url="file:///$(cygpath -m "$work/release")"
else
  release_url="file://$work/release"
fi

install() { # install <label> -> exit code of install.sh against the fake release
  local tmp="$work/runner-$1"
  mkdir -p "$tmp"
  RUNNER_OS=Linux RUNNER_ARCH=X64 RUNNER_TEMP="$tmp" INPUT_VERSION=v9.9.9 INPUT_BIN_DIR="" \
    GITHUB_ENV="$tmp/env" GITHUB_PATH="$tmp/path" \
    LIGHTTRACK_RELEASE_BASE="$release_url" \
    bash "$here/install.sh" >"$tmp/log" 2>&1
  echo $?
}

check "good archive installs" 0 "$(install good)"
check "installed binary is the archive's" "lt-runner 9.9.9" "$("$work/runner-good/lighttrack/bin/lt-runner")"
check "bin dir exported" "LT_BIN_DIR=$work/runner-good/lighttrack/bin" "$(cat "$work/runner-good/env")"

cp "$rel/$asset" "$work/orig"
printf 'tampered' >>"$rel/$asset"
check "tampered archive refused" 1 "$(install tampered)"
grep -q "checksum MISMATCH" "$work/runner-tampered/log"
check "tampered refusal names the mismatch" 0 $?
check "nothing installed from a tampered archive" no \
  "$([ -e "$work/runner-tampered/lighttrack/bin/lt-runner" ] && echo yes || echo no)"
cp "$work/orig" "$rel/$asset"

mv "$rel/SHA256SUMS" "$work/sums"
check "missing SHA256SUMS fails closed" 1 "$(install nosums)"
grep -q "has no SHA256SUMS" "$work/runner-nosums/log"
check "missing SHA256SUMS names the release" 0 $?

echo "0000  some-other-asset.tar.gz" >"$rel/SHA256SUMS"
check "asset absent from SHA256SUMS fails closed" 1 "$(install unlisted)"

while read -r code policy want; do
  GATE_CODE=$code INPUT_ON_UNVERIFIED=$policy REPORT="" bash "$here/decide.sh" >/dev/null
  check "decide code=$code on-unverified=$policy" "$want" $?
done <<'EOF'
0 warn 0
3 warn 1
4 warn 0
4 fail 1
1 warn 1
2 warn 1
EOF

[ "$fails" -eq 0 ] && echo "all passed" || echo "$fails failed"
[ "$fails" -eq 0 ]
