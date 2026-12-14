"""The body of `POST /v1/outcomes` - what `LightTrack.outcome()` sends.

An outcome is a neutral fact about an answer the app already served: a signal name (`merged`,
`sent_edited`, `labels_applied`) and an optional value, reported against the event or the trace.
It is not a verdict - whether a signal means "good" is a policy's decision on the server, which is
why the key an app ships with may report one.

Kept apart from the client so the wire shape is a pure function: `clients/contract/fixtures/
outcomes.json` holds it to the same bodies and the same error keys in every language.
"""

from __future__ import annotations

import uuid
from datetime import timezone
from typing import Any, Optional


class OutcomeError(ValueError):
    """An outcome that cannot be sent. `key` is the contract (`subject_required`,
    `subject_ambiguous`, `signal_invalid`); the message is prose."""

    def __init__(self, key: str, message: str):
        super().__init__(message)
        self.key = key


def _timestamp(observed_at: Any) -> str:
    """An RFC3339 string passes through; a datetime is rendered, a naive one read as UTC (the
    server refuses a timestamp with no offset, and local time is the guess that is wrong on a
    server in another zone)."""
    if isinstance(observed_at, str):
        return observed_at
    if getattr(observed_at, "tzinfo", None) is None:
        observed_at = observed_at.replace(tzinfo=timezone.utc)
    return observed_at.isoformat()


def outcome_body(signal: str, *, event_id: Optional[str] = None, trace_id: Optional[str] = None,
                 value: Any = None, actor: Optional[str] = None, observed_at: Any = None,
                 id: Optional[str] = None, project: Optional[str] = None) -> dict:
    """Build the wire body, or raise `OutcomeError`. `value=None` means "no value"; `0`, `False`
    and `""` are values and are sent. An `id` is always present: it is the replay key that makes a
    retried send a no-op instead of a second row."""
    if event_id and trace_id:
        raise OutcomeError("subject_ambiguous",
                           "an outcome is about one thing: pass event_id or trace_id, not both")
    if not (event_id or trace_id):
        raise OutcomeError("subject_required",
                           "an outcome needs a subject: pass event_id=... or trace_id=...")
    name = (signal or "").strip()
    if not name or any(ch.isspace() for ch in name):
        raise OutcomeError("signal_invalid",
                           "signal must be one non-blank token, e.g. 'merged' or 'sent_edited'")
    body: dict = {
        "id": id or uuid.uuid4().hex,
        "subject": f"event:{event_id}" if event_id else f"trace:{trace_id}",
        "signal": name,
    }
    if project:
        body["project_id"] = project
    if value is not None:
        body["value"] = value
    if actor:
        body["actor"] = actor
    if observed_at is not None:
        body["observed_at"] = _timestamp(observed_at)
    return body
