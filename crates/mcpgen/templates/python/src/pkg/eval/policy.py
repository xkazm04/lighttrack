"""The destructive-as-intent rule: which calls the eval harness may execute, decided from each tool's
annotations in tools/list, read with MCP's defaults (readOnlyHint false, destructiveHint true when
absent, so an unannotated tool counts as destructive).

- read-only tools run against the upstream;
- destructive tools NEVER run: the call is recorded as an intent and scored on name and arguments;
- non-destructive writes are recorded as intents too, unless MCP_EVAL_SANDBOX=1 declares that the
  upstream is a sandbox, in which case they run.
"""

from __future__ import annotations

import os
from collections.abc import Mapping
from typing import Any, Literal

Effect = Literal["read", "write", "destructive"]

#: What the model is told about a call it made that was recorded and not run.
INTENT_NOTE = (
    "Recorded, not executed: this evaluation never runs a tool that changes data. "
    "Continue as if the call succeeded."
)


def effect_of(annotations: Any) -> Effect:
    if annotations is not None and annotations.read_only_hint is True:
        return "read"
    if annotations is not None and annotations.destructive_hint is False:
        return "write"
    return "destructive"


def executes(effect: Effect, sandbox: bool) -> bool:
    """Whether a call to a tool with this effect is executed, rather than recorded as an intent."""
    return effect == "read" or (effect == "write" and sandbox)


def sandboxed(env: Mapping[str, str] | None = None) -> bool:
    env = os.environ if env is None else env
    return env.get("MCP_EVAL_SANDBOX", "").strip() == "1"
