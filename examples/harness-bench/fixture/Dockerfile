# The harness-bench check image: the fixture at its repository path, plus the grader's own copy of
# the tests. Build from the repository root:
#
#   docker build -t lt-harness-bench-fixture:v1 examples/harness-bench/fixture
#
# Nothing is installed at check time — the sandbox has no network.
FROM python:3.12-alpine
RUN apk add --no-cache git
# The patch a harness leaves is against repository paths, so the library sits at its own.
COPY textkit /fixture/examples/harness-bench/fixture/textkit
# Outside the tree the patch is applied to: a patch cannot rewrite its own grader.
COPY checks /checks
# The runner forces this uid on the container as well; an image that agrees fails less confusingly.
USER 10001:10001
