#!/bin/sh
# The check for every harness-bench task. Runs inside the sandbox; its exit code is the verdict.
#
#   /work/patch.diff   the candidate: the patch the harness left (written by the runner)
#   /fixture           the repository paths the patch is against, baked into the image, read-only
#   /checks            this script and the tests, baked into the image — the grader's own copy
#   $TASK              which task this case is (the case's `env`)
#
# FIXTURE, CHECKS and PATCH exist so the script can be tried outside the image.
set -eu
FIXTURE=${FIXTURE:-/fixture}
CHECKS=${CHECKS:-/checks}
PATCH=${PATCH:-/work/patch.diff}
WORK=${TMPDIR:-/tmp}/harness-bench-check

case "${TASK:-}" in
  slugify | wrap | median) ;;
  *)
    echo "unknown TASK '${TASK:-}' (expected slugify, wrap or median)" >&2
    exit 2
    ;;
esac

# The image's root is read-only, so the patch is applied to a copy.
rm -rf "$WORK"
mkdir -p "$WORK"
cp -R "$FIXTURE/." "$WORK/"
cd "$WORK"

# Only the library is the task's product. A patch that also edits the tests, or anything else in
# the repository, has those hunks left out: the tests that run are the image's.
export HOME="$WORK"
git apply --include='examples/harness-bench/fixture/textkit/*' "$PATCH"

cd examples/harness-bench/fixture
PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=. python "$CHECKS/test_$TASK.py"
