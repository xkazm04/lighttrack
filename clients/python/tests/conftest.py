"""Make the suite test the client *in this tree*, not whichever copy happens to be installed.

Without this, `python -m pytest clients/python/tests` from the repo root imports `lighttrack` from
site-packages if the package is installed anywhere on the machine — so the suite passes while
asserting nothing about the working tree, and a change to `clients/python/lighttrack/` is invisible
to its own tests until someone reinstalls. That is the worst shape a test suite can have: green, and
about the wrong code.

Prepending the package root to `sys.path` is enough, because `sys.path` order decides the winner and
`pytest`'s own rootdir insertion does not reach a package one directory up from the tests.
"""

import sys
from pathlib import Path

PACKAGE_ROOT = str(Path(__file__).resolve().parents[1])

if sys.path and sys.path[0] != PACKAGE_ROOT:
    # Drop any earlier copy of the same path so the entry we want is unambiguously first.
    sys.path = [PACKAGE_ROOT] + [p for p in sys.path if p != PACKAGE_ROOT]


import os

import pytest

#: Settings a developer's shell may carry. Left in place they steer a test at the real machine: the
#: default journal directory is machine-wide (`%TEMP%/lighttrack-spans`), where a test client's
#: start-up recovery would claim and delete a live process's journal, and the default URL is whatever
#: server happens to be listening on 127.0.0.1:8787.
_UNREACHABLE_URL = "http://127.0.0.1:1"
#: The one switch that is a test-runner instruction, not client configuration.
_RECORD_SWITCH = "LIGHTTRACK_UPDATE_FIXTURES"


@pytest.fixture(autouse=True)
def hermetic_env(monkeypatch, tmp_path):
    """Every test runs with LIGHTTRACK_* cleared, a private journal directory and an unreachable
    server, so no test can touch the machine's journal or a real local LightTrack."""
    for name in [n for n in os.environ if n.startswith("LIGHTTRACK_") and n != _RECORD_SWITCH]:
        monkeypatch.delenv(name)
    journal_dir = str(tmp_path / "journal")
    monkeypatch.setenv("LIGHTTRACK_JOURNAL_DIR", journal_dir)
    monkeypatch.setenv("LIGHTTRACK_URL", _UNREACHABLE_URL)
    return journal_dir
