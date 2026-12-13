#!/usr/bin/env bash
# Step 3 of the eval-gate Action: show the verdict where people look.
#
# Always appends the Markdown report to the job summary. On a pull request, with `comment: true`,
# keeps ONE sticky comment per PR up to date — found by the marker on its first line — so a
# re-run replaces the last verdict instead of stacking a new comment on top of a stale one. A
# comment that cannot be written (a fork PR's read-only token is the usual case) is a warning:
# presentation failing must not change the gate's result, which decide.sh owns.
#
# Env: REPORT_MD, INPUT_COMMENT, EVENT_NAME, PR_NUMBER, GITHUB_REPOSITORY, GH_TOKEN,
#      GITHUB_STEP_SUMMARY, GITHUB_OUTPUT.
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=ci/gate/lib.sh
. "$here/lib.sh"

md=${REPORT_MD:-}
if [ -z "$md" ] || [ ! -f "$md" ]; then
  echo "::warning::no gate report to publish"
  exit 0
fi
# The marker is the report's first line, one per spec, so two gates in one PR keep two comments.
marker=$(head -n 1 "$md" | tr -d '\r')
case "$marker" in
  "<!-- lighttrack-eval-gate:"*) ;;
  *) echo "::warning::the gate report has no comment marker; not commenting"; marker="" ;;
esac

if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  cat "$md" >>"$GITHUB_STEP_SUMMARY"
fi

case "${EVENT_NAME:-}" in
  pull_request | pull_request_target) ;;
  *) exit 0 ;;
esac
[ "${INPUT_COMMENT:-true}" = true ] || exit 0
# An empty marker would match every comment on the PR; never edit what is not ours.
[ -n "$marker" ] || exit 0
if [ -z "${PR_NUMBER:-}" ] || [ -z "${GITHUB_REPOSITORY:-}" ]; then
  echo "::warning::no pull request number in this event; not commenting"
  exit 0
fi
if ! command -v gh >/dev/null 2>&1; then
  echo "::warning::the GitHub CLI (gh) is not on this runner; not commenting"
  exit 0
fi

err=$(mktemp)
ids=$(mktemp)
url=""
# The first comment whose body starts with the marker is ours. Paginated: a long PR thread must
# not hide it on page two and grow a duplicate. A listing that failed is not "no comment yet" —
# posting then would stack a second one — so it stops here; and only a numeric id is an id (on an
# HTTP error gh prints the error body where the ids would be).
if gh api --paginate "repos/$GITHUB_REPOSITORY/issues/$PR_NUMBER/comments" \
  --jq ".[] | select(.body | startswith(\"$marker\")) | .id" >"$ids" 2>"$err"; then
  id=$(grep -E '^[0-9]+$' "$ids" | head -n 1)
  if [ -n "$id" ]; then
    url=$(gh api -X PATCH "repos/$GITHUB_REPOSITORY/issues/comments/$id" \
      -F "body=@$md" --jq .html_url 2>>"$err")
  else
    url=$(gh api -X POST "repos/$GITHUB_REPOSITORY/issues/$PR_NUMBER/comments" \
      -F "body=@$md" --jq .html_url 2>>"$err")
  fi
fi
url=$(printf '%s' "$url" | grep -E '^https://' | head -n 1)
if [ -n "$url" ]; then
  echo "gate comment: $url"
  lt_out comment-url "$url"
elif grep -qE "HTTP 403|Resource not accessible" "$err"; then
  echo "::warning::could not comment on PR #$PR_NUMBER (403: the token is read-only here, as on a" \
    "fork PR); the verdict is in the job summary."
else
  echo "::warning::could not comment on PR #$PR_NUMBER: $(lt_escape "$(tr '\n' ' ' <"$err")")"
fi
rm -f "$err" "$ids"
exit 0
