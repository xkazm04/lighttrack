# The first `exec`-dimension fixture image (docs/BENCHMARK_FRAMEWORK.md §3d).
#
# Deliberately the narrowest thing that can answer the question "did the model's code work":
# Python, pytest, one task, no network, nothing to install at case time.
#
# Why not a Rust/cargo image, which is what §3d's example shows? Because §3d's open question #2 is
# cold-start latency — exec time lands in the run report's p50/p95 columns as *our* latency, not the
# model's — and `cargo test` on a cold target directory would swamp the very number we are trying to
# measure first. Measure the floor with a fast harness, then decide what a slow one costs.
#
# Build and tag (both are server-side; the CLI uploads this context):
#   contree build -t lt-py-pytest:v1 fixtures/exec/python-pytest
#   contree images
#
# Then pin the resulting UUID in the rubric rather than the tag: a tag is mutable and stamps the
# verdict `best-effort`, a UUID stamps it `exact`.

FROM python:3.12-slim

# Baked at build time, never at case time. A case that installs its own dependencies is measuring
# the network, and its latency number would be about PyPI.
RUN pip install --no-cache-dir pytest==8.3.3

# The grader lives OUTSIDE the candidate's directory, root-owned and not writable: the candidate
# runs as an unprivileged user on a read-only root filesystem (DockerCli mounts a tmpfs over /work
# and /tmp only), so it can neither edit nor delete the thing grading it. A tmpfs over /work would also hide anything baked there, which is why the suite is not.
COPY --chmod=0444 test_solution.py /opt/grader/test_solution.py
RUN chmod 0555 /opt/grader

# The one directory the candidate writes (`/work/solution.py`). Owned by the sandbox user so it is
# writable even under a runner that does not mount a tmpfs; DockerCli mounts one with the same uid.
RUN mkdir -p /work && chown 10001:10001 /work
WORKDIR /work

# `solution` is imported from /work; no .pyc or pytest cache is written beside a read-only grader.
ENV PYTHONPATH=/work PYTHONDONTWRITEBYTECODE=1

# Unprivileged, and the same uid DockerCli forces with `--user` (a runner that ignores the image's
# USER still gets a non-root process from the flag; this makes the image safe on its own).
USER 10001:10001

# No placeholder solution.py: /work is a fresh tmpfs per case, so a baked file would be invisible.
# The grading command is `pytest -q -p no:cacheprovider /opt/grader`.
