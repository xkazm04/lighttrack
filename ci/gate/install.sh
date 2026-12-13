#!/usr/bin/env bash
# Step 1 of the eval-gate Action: put `lt-runner` and `lighttrack-api` on this runner.
#
# Either uses binaries the caller already built (INPUT_BIN_DIR) or downloads the release asset for
# this platform AND its SHA256SUMS, and refuses to install anything the checksum does not vouch
# for. A gate that would run an unverified binary is a gate someone else can make say "passed".
#
# Env: INPUT_BIN_DIR, INPUT_VERSION, ACTION_REF (the ref this action was referenced at),
#      LIGHTTRACK_RELEASE_BASE (default https://github.com/xkazm04/lighttrack/releases; a file://
#      URL works, which is how the self-test feeds it a fake release), RUNNER_OS, RUNNER_ARCH,
#      RUNNER_TEMP, GITHUB_ENV, GITHUB_PATH.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=ci/gate/lib.sh
. "$here/lib.sh"

exe=$(lt_exe)

publish_bin_dir() {
  local dir=$1
  if [ -n "${GITHUB_ENV:-}" ]; then
    echo "LT_BIN_DIR=$dir" >>"$GITHUB_ENV"
  fi
  if [ -n "${GITHUB_PATH:-}" ]; then
    printf '%s\n' "$(lt_native_path "$dir")" >>"$GITHUB_PATH"
  fi
  echo "LightTrack binaries: $dir"
  "$dir/lt-runner$exe" --version || true
}

if [ -n "${INPUT_BIN_DIR:-}" ]; then
  dir=$(cd "$INPUT_BIN_DIR" && pwd)
  [ -x "$dir/lt-runner$exe" ] || {
    echo "::error::bin-dir '$INPUT_BIN_DIR' has no lt-runner$exe"
    exit 1
  }
  publish_bin_dir "$dir"
  exit 0
fi

# The version: explicit input, else the tag this action was pinned at, else the latest release.
version=${INPUT_VERSION:-}
if [ -z "$version" ]; then
  case "${ACTION_REF:-${GITHUB_ACTION_REF:-}}" in
    v[0-9]*) version=${ACTION_REF:-$GITHUB_ACTION_REF} ;;
    *) version=latest ;;
  esac
fi
base=${LIGHTTRACK_RELEASE_BASE:-https://github.com/xkazm04/lighttrack/releases}
if [ "$version" = latest ]; then
  url="$base/latest/download"
else
  url="$base/download/$version"
fi

asset=$(lt_asset "${RUNNER_OS:?RUNNER_OS is not set}" "${RUNNER_ARCH:?RUNNER_ARCH is not set}" 2>&1) || {
  echo "::error::$asset"
  exit 1
}

root="${RUNNER_TEMP:?RUNNER_TEMP is not set}/lighttrack"
dl="$root/download"
dir="$root/bin"
rm -rf "$dl" "$dir"
mkdir -p "$dl" "$dir"

echo "downloading $url/$asset (release: $version)"
if ! curl -fsSL --retry 3 -o "$dl/SHA256SUMS" "$url/SHA256SUMS"; then
  echo "::error::release '$version' has no SHA256SUMS ($url/SHA256SUMS); refusing to install an" \
    "unverifiable binary. Pin a release that publishes checksums, or pass \`bin-dir\`."
  exit 1
fi
if ! curl -fsSL --retry 3 -o "$dl/$asset" "$url/$asset"; then
  echo "::error::release '$version' has no asset $asset ($url/$asset)."
  exit 1
fi

set +e
lt_verify_sum "$dl/SHA256SUMS" "$asset" "$dl/$asset"
rc=$?
set -e
case $rc in
  0) echo "sha256 verified: $asset" ;;
  1)
    echo "::error::checksum MISMATCH for $asset from release '$version' — refusing to install it."
    exit 1
    ;;
  *)
    echo "::error::SHA256SUMS of release '$version' does not list $asset; refusing to install it."
    exit 1
    ;;
esac

case "$asset" in
  *.tar.gz) tar -xzf "$dl/$asset" -C "$dir" ;;
  *.zip)
    if command -v unzip >/dev/null 2>&1; then
      unzip -q -o "$dl/$asset" -d "$dir"
    else
      powershell -NoProfile -Command \
        "Expand-Archive -Force -LiteralPath '$(lt_native_path "$dl/$asset")' -DestinationPath '$(lt_native_path "$dir")'"
    fi
    ;;
esac
chmod +x "$dir"/* 2>/dev/null || true
[ -x "$dir/lt-runner$exe" ] || {
  echo "::error::$asset did not contain lt-runner$exe"
  exit 1
}
publish_bin_dir "$dir"
