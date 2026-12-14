"""LightTrack client: wrap OpenAI / Anthropic / Gemini results and POST a normalized event.

Design goals:
- **Never break your app.** Every send is best-effort; exceptions are swallowed — but a failure is
  reported on stderr (rate-limited, `LIGHTTRACK_QUIET=1` to silence) instead of vanishing.
- **Never block the request path.** Events go on a background daemon thread by default; if the queue
  is full they are dropped rather than blocking the caller.
- **Zero third-party dependencies** (stdlib only) so it drops into any project.

The API derives the project from the API key and fills id / timestamp / cost, so the minimal event is
just `{provider, model, usage}`.
"""

from __future__ import annotations

import atexit
import json
import os
import queue
import re
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from dataclasses import dataclass, field
from typing import Any, Optional

from .admission import (Admit, AdmissionCache, BudgetExceeded, DEFAULT_ADMISSION_TTL_MS,
                        view_from_statuses)
from .diagnostics import (Diagnostics, diagnostic_kind, no_project_message, send_failure_message,
                          truncate)
from .journal import RECOVERED_TAG, SpanJournal, unsettled_error
from .limits import parse_limit_view
from .normalize import (META_ERROR_STATUS, META_ERROR_TYPE, META_PROVIDER, META_USAGE_UNREPORTED,
                        error_facts, norm_provider, original_provider, usage_block)
from .outcome import OutcomeError, outcome_body
from .pii import PII_RULES

_DEFAULT_URL = "http://127.0.0.1:8787"

#: Tag on the zero-usage event a locally-blocked call leaves behind.
BLOCKED_TAG = "lt_blocked_locally"

# Provider spelling aliases live in `normalize.py`: a collapsed spelling (`azure` -> openai) keeps the
# caller's original string in `metadata.lt_provider`, so the collapse no longer loses the vendor id.


def _get(obj: Any, *names: str) -> Any:
    """First present attribute or dict key from `obj` (handles SDK objects and plain dicts)."""
    if obj is None:
        return None
    for n in names:
        if isinstance(obj, dict):
            if n in obj:
                return obj[n]
        elif hasattr(obj, n):
            return getattr(obj, n)
    return None


def _count(v: Any) -> Optional[int]:
    """A token count the provider reported, or None when it did not: an absent count is NOT zero."""
    return int(v) if isinstance(v, (int, float)) and not isinstance(v, bool) else None


def _extract_openai(resp: Any):
    usage = _get(resp, "usage")
    inp = _get(usage, "prompt_tokens", "input_tokens")
    out = _get(usage, "completion_tokens", "output_tokens")
    # An embeddings response reports `total_tokens` and no completion count: the output is then
    # MEASURED as total - input (0), not absent. Without a total, a missing count stays missing.
    total = _count(_get(usage, "total_tokens"))
    if out is None and total is not None and _count(inp) is not None:
        out = max(0, total - _count(inp))
    # The Responses API renamed the pair AND moved the cache counter: `input_tokens_details`, not
    # `prompt_tokens_details`. Reading only the older place reported every cached Responses call as
    # uncached, which the price book then charged at full input rate.
    cached = _get(_get(usage, "prompt_tokens_details"), "cached_tokens")
    if cached is None:
        cached = _get(_get(usage, "input_tokens_details"), "cached_tokens")
    return (_get(resp, "model"), _count(inp), _count(out), _count(cached))


def _extract_anthropic(resp: Any):
    usage = _get(resp, "usage")
    # Anthropic's `input_tokens` is only the UNCACHED remainder: cache reads and cache writes are
    # counted beside it. The event convention is the whole prompt with `cached_input` a subset of it
    # (the price book bills `input - cached_input`), so the two cache counters are added back in. Left
    # as reported, the fresh tokens saturated away against a larger cache read and cache writes were
    # never billed. Cache-write tokens then bill at the input rate: the price book has no write rate.
    read = _get(usage, "cache_read_input_tokens")
    write = _get(usage, "cache_creation_input_tokens")
    parts = [_count(x) for x in (_get(usage, "input_tokens"), read, write)]
    inp = None if all(x is None for x in parts) else sum(x or 0 for x in parts)
    return (_get(resp, "model"), inp, _count(_get(usage, "output_tokens")), _count(read))


def _extract_gemini(resp: Any):
    um = _get(resp, "usage_metadata", "usageMetadata")
    inp = _count(_get(um, "prompt_token_count", "promptTokenCount"))
    # Answer + thoughts: a thinking model's thoughts are billed as output, and the answer count alone
    # priced a long-thinking call as a short one.
    parts = [_count(_get(um, "candidates_token_count", "candidatesTokenCount")),
             _count(_get(um, "thoughts_token_count", "thoughtsTokenCount"))]
    out = None if all(x is None for x in parts) else sum(x or 0 for x in parts)
    cached = _count(_get(um, "cached_content_token_count", "cachedContentTokenCount"))
    return (_get(resp, "model_version", "modelVersion"), inp, out, cached)


# ---- Output guardrails ------------------------------------------------------

#: Compiled once. `PII_RULES` is generated from the server's own scrubber (see `lighttrack.pii`).
_PII_COMPILED = [(r["kind"], re.compile(r["pattern"])) for r in PII_RULES]


def pii_kinds(text: str) -> list:
    """The PII families present in `text`, in rule order, each reported once.

    A kind is a family, not a regex: a phone number has three shapes and a secret three prefixes, and
    a caller wants to know *a phone number leaked*, not which of three patterns noticed.
    """
    found = []
    for kind, rx in _PII_COMPILED:
        if kind not in found and rx.search(text):
            found.append(kind)
    return found


@dataclass
class GuardResult:
    ok: bool
    violations: list
    checks: dict = field(default_factory=dict)


def guard(output: str, rules: dict) -> GuardResult:
    """Deterministic, network-free output validation — runs inline in the request path.

    Pure: returns a verdict; the caller decides what to do (retry / fallback / block). Mirrors the
    TS/Rust `guard`. Supported `rules` keys: `json` (bool), `json_keys` (list[str], implies json),
    `max_words`, `min_words`, `max_chars`, `must_include` (list[str]), `must_match` (regex str),
    `must_not_match` (list[regex str]), `no_pii` (bool).
    """
    violations: list = []
    checks: dict = {}

    def record(key: str, passed: bool, msg: str = "") -> None:
        checks[key] = passed
        if not passed:
            violations.append(msg)

    json_keys = rules.get("json_keys") or []
    want_json = bool(rules.get("json")) or len(json_keys) > 0
    parsed = None
    if want_json:
        try:
            parsed = json.loads(output.strip())
            record("json", True)
        except Exception:
            record("json", False, "output is not valid JSON")
    if json_keys and parsed is not None:
        # Valid JSON that is not an object (`[1, 2]`, `"text"`, `42`) cannot carry the required
        # keys: every one of them is missing. Skipping the check here let such an output pass with
        # only "json: ok" recorded, while the Rust/TS guards refused it — one contract, two verdicts.
        present = parsed if isinstance(parsed, dict) else {}
        for k in json_keys:
            record(f"key:{k}", k in present, f"missing required JSON key '{k}'")

    stripped = output.strip()
    words = len(stripped.split()) if stripped else 0
    if (mw := rules.get("max_words")) is not None:
        record("max_words", words <= mw, f"too long: {words} words > {mw}")
    if (mnw := rules.get("min_words")) is not None:
        record("min_words", words >= mnw, f"too short: {words} words < {mnw}")
    if (mc := rules.get("max_chars")) is not None:
        record("max_chars", len(output) <= mc, f"too long: {len(output)} chars > {mc}")
    for s in rules.get("must_include") or []:
        record(f"include:{s}", s in output, f'must include "{s}"')
    if (mm := rules.get("must_match")) is not None:
        record("must_match", re.search(mm, output) is not None, f"must match {mm}")
    for pat in rules.get("must_not_match") or []:
        record(f"not_match:{pat}", re.search(pat, output) is None, f"must not match {pat}")
    if rules.get("no_pii"):
        kinds = pii_kinds(output)
        for kind in kinds:
            record(f"pii:{kind}", False, f"contains {kind}-like PII")
        if not kinds:
            record("no_pii", True)

    return GuardResult(ok=len(violations) == 0, violations=violations, checks=checks)


def _error_body(e: "urllib.error.HTTPError") -> str:
    """The server's explanation of a rejection — that string is the whole point of the diagnostic."""
    try:
        return truncate(e.read().decode("utf-8", "replace"))
    except Exception:
        return ""


class RelayError(Exception):
    """A relay call failed (network error or non-2xx). Unlike telemetry, relay enqueue/status is a
    functional call the app depends on, so failures raise instead of being swallowed.

    `code` carries the API's own error code when the response had one, so a caller can act on the
    *kind* of failure instead of pattern-matching a message. The one worth branching on is
    `relay_unroutable` (`is_unroutable`): no enrolled device advertises that action type, so unlike
    a timeout or a 503 the call will not succeed on a retry -- the fix is the action type's
    spelling, or a device's advertised capabilities."""

    def __init__(self, message: str, *, code: Optional[str] = None,
                 status: Optional[int] = None):
        super().__init__(message)
        self.code = code
        self.status = status

    @property
    def is_unroutable(self) -> bool:
        """Whether nothing in the fleet can ever run that action type (HTTP 422)."""
        return self.code == "relay_unroutable"


def error_code(body: str) -> Optional[str]:
    """The API's error code out of an error body, or None when the body is not one.

    Deliberately total: an error response is exactly when a body is least likely to be well-formed
    (a proxy's HTML, a truncated stream), and a parse failure here must degrade to "no code" rather
    than replace the real failure with a JSON error nobody can act on."""
    try:
        code = json.loads(body).get("error", {}).get("code")
    except Exception:
        return None
    return code if isinstance(code, str) else None


class LightTrack:
    def __init__(self, base_url: Optional[str] = None, api_key: Optional[str] = None, *,
                 project: Optional[str] = None, source: Optional[str] = None,
                 tags: Optional[list] = None, enabled: bool = True, async_: bool = True,
                 timeout: float = 2.0, max_queue: int = 1000, quiet: Optional[bool] = None,
                 journal: Optional[bool] = None, journal_dir: Optional[str] = None,
                 enforce: Optional[str] = None, admission_ttl_ms: int = DEFAULT_ADMISSION_TTL_MS,
                 record_blocked: bool = False):
        """`quiet=True` (or `LIGHTTRACK_QUIET=1`) suppresses the stderr diagnostics that a dropped or
        rejected event otherwise reports; `None` defers to the env var.

        `journal=False` (or `LIGHTTRACK_JOURNAL=0`) turns off the crash-surviving breadcrumb that
        makes a call which began but never reported an outcome recoverable — see `journal.py` for
        what that costs and what it buys.

        `enforce` turns on pre-spend admission (see `admission.py`): `"block"` raises
        `BudgetExceeded` instead of making a call the project's caps would turn away, `"warn"` logs
        and proceeds, `"off"` (the default, also read from `LIGHTTRACK_ENFORCE`) only observes. Off
        by default deliberately: adding an observability SDK must not change what an app does.

        `record_blocked=True` records a locally-blocked call as a zero-usage event tagged
        `lt_blocked_locally` — it is not spend and is never recorded as spend, but it is traffic the
        app attempted, and a rollup that cannot see it reads as a quiet week rather than a throttled
        one. Off by default because the event costs an ingest write against the very cap that
        refused the call; while it is off, a refusal under `enforce="block"` is not silent: it is
        reported on stderr (rate-limited) as `blocked-unrecorded`, and the caller gets the raise."""
        self.base_url = (base_url or os.environ.get("LIGHTTRACK_URL", _DEFAULT_URL)).rstrip("/")
        self.api_key = api_key or os.environ.get("LIGHTTRACK_KEY") or None
        # A project key derives the project server-side; set `project` only for dev mode (no key) or
        # an admin key ingesting into a specific project.
        self.project = project or os.environ.get("LIGHTTRACK_PROJECT") or None
        self.source = source
        self.default_tags = list(tags or [])
        self.enabled = enabled
        self.timeout = timeout
        self.diag = Diagnostics(quiet)
        self._async = async_
        self._q: "queue.Queue[Optional[tuple]]" = queue.Queue(maxsize=max_queue)
        self._closed = False
        self._worker: Optional[threading.Thread] = None
        self.journal = SpanJournal(enabled=journal, directory=journal_dir)
        if self.journal.config_problem:
            self.diag.warn("journal-config", "span journal: " + self.journal.config_problem)
        self.enforce = enforce or os.environ.get("LIGHTTRACK_ENFORCE") or "off"
        self.record_blocked = record_blocked
        #: What the server last said about this project's caps, and the pre-spend verdict taken from
        #: it. Public so a host app can ask `lt.limits.admit(...)` directly, or seed it in a test.
        self.limits = AdmissionCache(ttl_ms=admission_ttl_ms)
        self._refresh_lock = threading.Lock()
        if enabled and async_:
            self._worker = threading.Thread(target=self._run, name="lighttrack", daemon=True)
            self._worker.start()
            atexit.register(self.close)
        if enabled:
            # Report the calls a previous process began and never settled, before anything else this
            # client sends. This is the whole point of the journal: it is a *later* client on the
            # same machine that turns a killed process's in-flight calls back into records.
            self.recover_unsettled_spans()

    # ---- public API ----
    def track(self, provider: str, model: Optional[str], *, name: Optional[str] = None,
              input_tokens: Optional[int] = None,
              output_tokens: Optional[int] = None, cached_input: Optional[int] = None,
              operation: Optional[str] = None, latency_ms: Optional[int] = None,
              status: Optional[str] = None, error: Optional[str] = None, input: Any = None,
              output: Any = None, tags: Optional[list] = None, trace_id: Optional[str] = None,
              span_id: Optional[str] = None, parent_span_id: Optional[str] = None,
              metadata: Any = None, project: Optional[str] = None,
              usage_unknown: bool = False, error_type: Optional[str] = None,
              error_status: Optional[int] = None, event_id: Optional[str] = None) -> None:
        """Record one LLM call. Returns immediately; the event is sent best-effort.

        A token count left as `None` (the default) was not measured: it is omitted from the wire
        `usage`, never sent as 0, and named in `metadata.lt_usage_unreported` (e.g. `["input",
        "output"]`). The server still defaults a missing count to 0, so that marker, not the number,
        is what tells a measured zero from an unobserved count. `usage_unknown=True` declares all of
        them unobserved (a recovered unsettled span) whatever was passed.

        `event_id` pins the event's id (default: a fresh one) — the wrappers pass the id `gate()`
        drew its shed ticket with, so the draw and the recorded event are the same call."""
        if not self.enabled:
            return
        usage, unreported = usage_block(input_tokens, output_tokens, cached_input,
                                        unknown=usage_unknown)
        norm = norm_provider(provider)
        # A client-minted id is the idempotence key: the server acknowledges a re-sent POST of the
        # same id (and the same call) as a duplicate instead of storing it twice.
        ev: dict = {"id": event_id or uuid.uuid4().hex, "provider": norm, "model": model or "unknown"}
        if usage is not None:
            ev["usage"] = usage
        meta = dict(metadata) if isinstance(metadata, dict) else metadata
        if isinstance(meta, dict) or meta is None:
            meta = meta or {}
            orig = original_provider(provider, norm)
            if orig:
                meta.setdefault(META_PROVIDER, orig)
            if unreported:
                meta.setdefault(META_USAGE_UNREPORTED, unreported)
            if error_type:
                meta.setdefault(META_ERROR_TYPE, error_type)
            if error_status is not None:
                meta.setdefault(META_ERROR_STATUS, int(error_status))
        metadata = meta
        pid = project or self.project
        if pid:
            ev["project_id"] = pid
        if name:
            ev["name"] = name
        if operation:
            ev["operation"] = operation
        if latency_ms is not None:
            ev["latency_ms"] = int(latency_ms)
        if error:
            ev["error"] = error
            status = status or "error"
        if status:
            ev["status"] = status
        if input is not None:
            ev["input"] = input
        if output is not None:
            ev["output"] = output
        all_tags = self.default_tags + list(tags or [])
        if all_tags:
            ev["tags"] = all_tags
        if trace_id:
            ev["trace_id"] = trace_id
        if span_id:
            ev["span_id"] = span_id
        if parent_span_id:
            ev["parent_span_id"] = parent_span_id
        if self.source:
            ev["source"] = self.source
        if metadata:
            ev["metadata"] = metadata
        self._emit(ev)

    def track_openai(self, response: Any, *, model: Optional[str] = None, **kw) -> None:
        m, i, o, c = _extract_openai(response)
        self.track("openai", model or m, input_tokens=i, output_tokens=o, cached_input=c, **kw)

    def track_anthropic(self, response: Any, *, model: Optional[str] = None, **kw) -> None:
        m, i, o, c = _extract_anthropic(response)
        self.track("anthropic", model or m, input_tokens=i, output_tokens=o, cached_input=c, **kw)

    def track_gemini(self, response: Any, *, model: Optional[str] = None, **kw) -> None:
        m, i, o, c = _extract_gemini(response)
        self.track("google", model or m, input_tokens=i, output_tokens=o, cached_input=c, **kw)

    def track_guard(self, output: str, rules: dict, *, name: Optional[str] = None,
                    project: Optional[str] = None) -> GuardResult:
        """Validate `output` against `guard` rules and record the verdict as a score (fire-and-forget)
        so guardrail pass-rates are observable. Returns the verdict so the caller can act
        (retry / fallback / block). Never blocks or raises."""
        result = guard(output, rules)
        if self.enabled:
            score: dict = {
                "rubric": f"guard:{name}" if name else "guard",
                "value": 1 if result.ok else 0,
                "max": 1,
                "pass": result.ok,
                "reasoning": "; ".join(result.violations) or "all checks passed",
                "scored_by": f"guard:{self.source}" if self.source else "lighttrack-guard",
            }
            pid = project or self.project
            if pid:
                score["project_id"] = pid
            self._emit(score, "/v1/scores")
        return result

    def outcome(self, signal: str, *, event_id: Optional[str] = None,
                trace_id: Optional[str] = None, value: Any = None, actor: Optional[str] = None,
                observed_at: Any = None, id: Optional[str] = None,
                project: Optional[str] = None) -> Optional[str]:
        """Report what happened to an answer after it was served (fire-and-forget; docs/OUTCOMES.md).

        `signal` is a fact in your own vocabulary (`merged`, `sent_edited`, `thumb`), about the
        event (`event_id=` - the id you passed to `track(event_id=...)`) or the whole trace
        (`trace_id=`). `value` is any JSON detail. It is not a verdict: a policy on the server
        decides what a signal counts as.

        Returns the outcome's id (pass your own `id` to make a re-sent batch a replay), or `None`
        when nothing was sent - the client is disabled, or the call was malformed, which is
        reported on stderr rather than raised. Never blocks or raises."""
        if not self.enabled:
            return None
        try:
            body = outcome_body(signal, event_id=event_id, trace_id=trace_id, value=value,
                                actor=actor, observed_at=observed_at, id=id,
                                project=project or self.project)
        except OutcomeError as e:
            self.diag.warn("outcome-invalid", f"outcome not sent ({e.key}): {e}")
            return None
        self._emit(body, "/v1/outcomes")
        return body["id"]

    # ---- relay (cloud→device tasks; docs/RELAY.md) ----
    def relay_task(self, action_type: str, payload: Any = None, *,
                   idempotency_key: Optional[str] = None, source: Optional[str] = None,
                   max_attempts: Optional[int] = None, retry_interval_secs: Optional[int] = None,
                   project: Optional[str] = None) -> dict:
        """Enqueue a task for the enrolled local device (executed via Claude Code, offline-tolerant).
        Synchronous; returns the task dict (re-enqueueing an `idempotency_key` returns the existing
        task). Raises `RelayError` on failure.

        The returned task carries an `admission` verdict (M18): `{"verdict": "queued",
        "eligible_devices": N}` says how much of the fleet advertises this action type -- `0` means
        no devices are enrolled at all (the legacy single-device deployment), never that an enrolled
        fleet declined it. An action type nothing advertises does not come back as a task at all: it
        raises `RelayError` with `is_unroutable`, because a queued task nothing can lease is a
        slow-motion dead letter."""
        body: dict = {"action_type": action_type}
        if payload is not None:
            body["payload"] = payload
        if idempotency_key:
            body["idempotency_key"] = idempotency_key
        if source or self.source:
            body["source"] = source or self.source
        if max_attempts is not None:
            body["max_attempts"] = int(max_attempts)
        if retry_interval_secs is not None:
            body["retry_interval_secs"] = int(retry_interval_secs)
        pid = project or self.project
        if pid:
            body["project_id"] = pid
        return self._request("POST", "/v1/relay/tasks", body)

    def get_relay_task(self, task_id: str) -> dict:
        """Fetch one relay task (status / result / error). Raises `RelayError` on failure."""
        return self._request("GET", f"/v1/relay/tasks/{task_id}")

    def wait_relay_task(self, task_id: str, *, timeout: float = 1200.0,
                        interval: float = 15.0) -> dict:
        """Poll until the task settles (`succeeded` | `dead`) or `timeout` elapses; returns the last
        seen task either way. Relay work is offline-tolerant by design — retries may span 5h
        windows — so only wait on tasks you expect the device to pick up promptly."""
        deadline = time.monotonic() + timeout
        while True:
            task = self.get_relay_task(task_id)
            if task.get("status") in ("succeeded", "dead") or time.monotonic() >= deadline:
                return task
            time.sleep(min(interval, max(0.0, deadline - time.monotonic())))

    def recover_unsettled_spans(self) -> int:
        """Turn every abandoned journal breadcrumb into a real event and return how many were sent.

        Called automatically at construction; exposed so a supervisor that never constructs a
        client in the crashed process's place can still drain the journal. The emitted event says
        `status="error"` with an explicit unsettled reason and the `RECOVERED_TAG` tag — never
        `success`, and with NO usage object rather than a fabricated zero-token, zero-cost one,
        because nothing reported an outcome (the world stopped). The server has no dedicated
        "interrupted" status yet; the tag is the discriminator until it does.
        """
        sent = 0
        try:
            records = self.journal.recover()
        except Exception as err:
            # The count is honestly 0, but 0 must not read as "nothing was abandoned".
            self.diag.warn(
                "journal-recover",
                "could not read the span journal directory, so abandoned calls from a crashed "
                "process (if any) were not recovered: {}".format(str(err)[:200]),
            )
            return 0
        for rec in records:
            try:
                self.track(
                    rec.get("p") or "unknown",
                    rec.get("m"),
                    name=rec.get("n"),
                    operation=rec.get("op"),
                    status="error",
                    error=unsettled_error(rec),
                    trace_id=rec.get("tr"),
                    span_id=rec.get("sp"),
                    parent_span_id=rec.get("ps"),
                    tags=[RECOVERED_TAG],
                    project=rec.get("pj"),
                    usage_unknown=True,
                )
                sent += 1
            except Exception:
                continue
        if sent:
            self.diag.warn(
                "unsettled-spans",
                f"recovered {sent} call(s) that began but never reported an outcome (a previous "
                f"process was killed mid-call). They are recorded with status=error and the "
                f"'{RECOVERED_TAG}' tag; their token counts and cost are unknown, not zero.",
            )
        return sent

    def span(self, provider: str, model: Optional[str], **kw) -> "Span":
        """Time a call and auto-track on exit: `with lt.span("openai","gpt-4o") as s: ...; s.set_openai(resp)`."""
        return Span(self, provider, model, **kw)

    def wrap(self, client: Any, *, name: Optional[str] = None) -> Any:
        """Auto-instrument an OpenAI / Anthropic / Gemini SDK client *instance* so every call it makes
        is tracked through this client. Returns the same object (drop-in): `client = lt.wrap(OpenAI())`.
        `name` is the use-case the calls are recorded and cap-scoped under."""
        from .instrument import wrap as _wrap
        return _wrap(client, lt=self, name=name)

    def instrument(self, providers: Optional[list] = None) -> "LightTrack":
        """Monkey-patch the installed provider SDK *classes* so every client auto-tracks through this
        instance. `providers` optionally restricts to a subset (e.g. `["openai"]`)."""
        from .instrument import instrument as _instrument
        return _instrument(self, providers=providers)

    def admit(self, name: Optional[str] = None, event_id: Optional[str] = None) -> Admit:
        """Would a call be admitted right now? Pure and instant — decided from the last ingest
        response this client saw, with no round trip (see `admission.py`)."""
        return self.limits.admit(name=name, event_id=event_id)

    def gate(self, name: Optional[str] = None) -> Optional[str]:
        """The enforcement gate the instrumentation wrappers call before a provider call.

        Raises `BudgetExceeded` under `enforce="block"`, warns under `"warn"`, and is a no-op under
        `"off"`. A stale view kicks off one background refresh and still admits — the decision never
        waits on the network.

        Returns the event id the shed lottery was drawn with (None when the gate is off). The client
        mints event ids, so the draw and the recorded event can be the SAME id: pass it to `track()`
        as `event_id` and the local shed set matches the server's, not just its rate.
        """
        if self.enforce == "off" or not self.enabled:
            return None
        event_id = uuid.uuid4().hex
        verdict = self.limits.admit(name=name, event_id=event_id)
        if verdict.stale:
            self._refresh_limits_async()
        if verdict.ok:
            return event_id
        # Recording is opt-in (see `record_blocked`); when it is off, say so on stderr instead of
        # leaving no trace at all that a call was refused.
        blocking = self.enforce != "warn"
        if self.record_blocked:
            # Under "warn" the call goes ahead under `event_id`, so the refusal gets its own id.
            self._record_blocked(name, verdict, event_id if blocking else None)
        elif blocking:
            self.diag.warn(
                "blocked-unrecorded",
                f"{name or 'a call'} was refused locally ({verdict.reason}) and is not recorded: "
                "record_blocked is off, so no event reaches LightTrack for it. Set "
                "record_blocked=True to count refused calls as traffic.",
            )
        msg = f"LightTrack: {name or 'this call'} refused before it was made ({verdict.reason})"
        if self.enforce == "warn":
            self.diag.warn("budget", f'{msg}. enforce="warn", so the call is proceeding anyway.')
            return event_id
        raise BudgetExceeded(verdict, 'Use enforce="warn" to log instead of raising.')

    def _record_blocked(self, name: Optional[str], verdict: Admit,
                        event_id: Optional[str] = None) -> None:
        """Record a call this client refused: real traffic, zero usage, and explicitly not spend."""
        self.track(
            "lighttrack", "blocked", name=name, status="error", event_id=event_id,
            input_tokens=0, output_tokens=0,  # the call was never made: zero is MEASURED here
            error=f"blocked locally by pre-spend admission ({verdict.reason})",
            tags=[BLOCKED_TAG],
            metadata={"lt_admit_reason": verdict.reason,
                      "lt_retry_after_secs": verdict.retry_after_secs},
        )

    def refresh_limits(self) -> None:
        """Refresh the limit view from `GET /v1/limits/status`. Best-effort: a failure leaves the
        old view in place (fail open)."""
        try:
            q = f"?project={urllib.parse.quote(self.project)}" if self.project else ""
            body = self._request("GET", f"/v1/limits/status{q}")
            view = view_from_statuses(body.get("statuses"))
            if view is not None:
                self.limits.observe(view)
        except Exception as err:
            # An unreachable status endpoint must not change what the app does (fail open) - but it
            # does mean the admission view is NOT being refreshed, which the app should be able to
            # find out: every verdict from here on is stale-and-admitted, not checked-and-clean.
            self.diag.warn(
                "limits-refresh",
                "could not refresh the project's limit view ({}); pre-spend admission is "
                "failing open on stale or missing evidence, so caps are NOT being enforced "
                "locally until a refresh succeeds.".format(truncate(f"{type(err).__name__}: {err}")),
            )

    def _refresh_limits_async(self) -> None:
        """One poll per stale burst, off the caller's thread."""
        if not self._refresh_lock.acquire(blocking=False):
            return

        def run() -> None:
            try:
                self.refresh_limits()
            finally:
                self._refresh_lock.release()

        threading.Thread(target=run, name="lighttrack-limits", daemon=True).start()

    def flush(self, timeout: float = 5.0) -> None:
        """Wait (up to `timeout`) until every queued event has been *sent*, not merely dequeued.

        `Queue.empty()` turns true the moment the worker takes the last item, while its POST is still
        in flight — so a caller that flushed and then exited could lose the final event. The
        unfinished-task count only drops when the worker calls `task_done()` after the send.
        """
        if not (self.enabled and self._async):
            return
        deadline = time.monotonic() + timeout
        while self._q.unfinished_tasks and time.monotonic() < deadline:
            time.sleep(0.01)

    def close(self) -> None:
        if self._closed:
            return
        self._closed = True
        if self._worker:
            self.flush()
            self._q.put(None)  # sentinel: stop the worker
            self._worker.join(timeout=self.timeout + 1.0)
        # An orderly shutdown retires its own breadcrumbs; the stale window is the price of *crash*
        # detection and there is no reason to pay it on a clean exit.
        self.journal.close()

    def __enter__(self) -> "LightTrack":
        return self

    def __exit__(self, *exc) -> bool:
        self.close()
        return False

    # ---- internals ----
    def _emit(self, body: dict, path: str = "/v1/events") -> None:
        self._preflight(body)
        if self._async:
            try:
                self._q.put_nowait((path, body))
            except queue.Full:
                # Drop rather than block the caller — but say so, or a saturated queue silently
                # deletes telemetry and looks exactly like "the app made no LLM calls".
                self.diag.warn(
                    "queue-full",
                    f"queue is full ({self._q.maxsize} pending) — dropping events. The LightTrack "
                    "server is slow or unreachable; raise max_queue if this is bursty traffic.",
                )
        else:
            self._post(path, body)

    def _preflight(self, body: dict) -> None:
        """Catch the misconfiguration that is guaranteed to fail *before* spending a round trip on it:
        no project and no API key means the server has no way to attribute the event and will 400."""
        if not body.get("project_id") and not self.api_key:
            self.diag.warn("no-project", no_project_message(self.base_url))

    def _run(self) -> None:
        while True:
            item = self._q.get()
            if item is None:
                self._q.task_done()
                break
            path, body = item
            self._post(path, body)
            self._q.task_done()

    def _request(self, method: str, path: str, body: Optional[dict] = None) -> dict:
        """Synchronous request that returns the parsed JSON response and raises `RelayError` on
        any failure — for functional calls (relay), not telemetry."""
        headers = {"Content-Type": "application/json"}
        if self.api_key:
            headers["Authorization"] = f"Bearer {self.api_key}"
        data = json.dumps(body).encode("utf-8") if body is not None else None
        req = urllib.request.Request(f"{self.base_url}{path}", data=data, headers=headers, method=method)
        try:
            with urllib.request.urlopen(req, timeout=max(self.timeout, 10.0)) as resp:
                return json.loads(resp.read().decode("utf-8"))
        except urllib.error.HTTPError as e:
            body = e.read().decode("utf-8", "replace")
            raise RelayError(
                f"{method} {path} -> HTTP {e.code}: {body}",
                code=error_code(body),
                status=e.code,
            ) from e
        except Exception as e:
            raise RelayError(f"{method} {path} failed: {e}") from e

    def _post(self, path: str, body: dict) -> None:
        """Best-effort POST: never raises into the host app, but reports what went wrong on stderr
        (rate-limited per error kind) so a failing pipeline is discoverable rather than silent."""
        ctx = {"has_project": bool(body.get("project_id")), "has_key": bool(self.api_key)}
        try:
            data = json.dumps(body).encode("utf-8")
            headers = {"Content-Type": "application/json"}
            if self.api_key:
                headers["Authorization"] = f"Bearer {self.api_key}"
            req = urllib.request.Request(f"{self.base_url}{path}", data=data, headers=headers,
                                         method="POST")
            with urllib.request.urlopen(req, timeout=self.timeout) as resp:
                # Every ingest response, accepted or refused, is evidence about the project's
                # position. Reading it here is what makes `admit()` answer from the wall the app is
                # actually near, rather than from a poll it never makes.
                self._observe_limits(resp.status, resp.headers, resp.read())
        except urllib.error.HTTPError as e:
            body = _error_body(e)
            self._observe_limits(e.code, e.headers, body)
            self.diag.warn(diagnostic_kind(e.code), send_failure_message(
                self.base_url, path, f"HTTP {e.code} {body}", status=e.code, **ctx))
        except Exception as e:
            # urlopen surfaces a timeout either directly or wrapped in URLError.reason, so both are
            # checked: a timeout bucketed as "network" hides behind (and crowds out) real connection
            # failures, which is exactly the confusion the per-kind rate limiter exists to avoid.
            timed_out = isinstance(e, TimeoutError) or isinstance(getattr(e, "reason", None), TimeoutError)
            self.diag.warn(diagnostic_kind(timed_out=timed_out), send_failure_message(
                self.base_url, path, f"{type(e).__name__}: {e}", **ctx))

    def _observe_limits(self, status: int, headers: Any, raw: Any) -> None:
        """Fold one ingest response into the admission cache. Never raises into the send path."""
        try:
            if isinstance(raw, (bytes, bytearray)):
                raw = raw.decode("utf-8", "replace")
            try:
                body = json.loads(raw) if raw else None
            except Exception:
                # A proxy's HTML, a truncated stream — the status and headers still carry the signal.
                body = None
            self.limits.observe(parse_limit_view(status, dict(headers.items()) if headers else None,
                                                 body))
        except Exception:
            pass


class Span:
    """A timing context manager that tracks one call on exit (latency measured automatically).

    The event is still sent on exit — that is when the usage and the outcome are known. What
    changed: `__enter__` also writes a crash-surviving breadcrumb (see `journal.py`), so a process
    killed between enter and exit no longer erases the call entirely. Exit retires the breadcrumb.
    """

    def __init__(self, client: LightTrack, provider: str, model: Optional[str], **kw):
        self._c = client
        self._provider = provider
        self._model = model
        self._kw = kw
        self._usage = {"input_tokens": None, "output_tokens": None, "cached_input": None}
        self._t0: Optional[float] = None
        self._jkey: Optional[int] = None

    def __enter__(self) -> "Span":
        self._t0 = time.perf_counter()
        self._jkey = self._c.journal.begin({
            "p": self._provider,
            "m": self._model,
            "n": self._kw.get("name"),
            "op": self._kw.get("operation"),
            "tr": self._kw.get("trace_id"),
            "sp": self._kw.get("span_id"),
            "ps": self._kw.get("parent_span_id"),
            "pj": self._kw.get("project"),
        })
        return self

    def set_usage(self, input_tokens: Optional[int] = None, output_tokens: Optional[int] = None,
                  cached_input: Optional[int] = None) -> "Span":
        self._usage = {"input_tokens": input_tokens, "output_tokens": output_tokens, "cached_input": cached_input}
        return self

    def set_openai(self, resp: Any) -> "Span":
        m, i, o, c = _extract_openai(resp)
        self._model = self._model or m
        return self.set_usage(i, o, c)

    def set_anthropic(self, resp: Any) -> "Span":
        m, i, o, c = _extract_anthropic(resp)
        self._model = self._model or m
        return self.set_usage(i, o, c)

    def set_gemini(self, resp: Any) -> "Span":
        m, i, o, c = _extract_gemini(resp)
        self._model = self._model or m
        return self.set_usage(i, o, c)

    def __exit__(self, exc_type, exc, tb) -> bool:
        latency = int((time.perf_counter() - self._t0) * 1000) if self._t0 is not None else None
        try:
            self._c.track(
                self._provider, self._model, latency_ms=latency,
                status="error" if exc_type else None,
                error=str(exc) if exc else None,
                error_type=error_facts(exc).get("type") if exc else None,
                error_status=error_facts(exc).get("status") if exc else None,
                input_tokens=self._usage["input_tokens"], output_tokens=self._usage["output_tokens"],
                cached_input=self._usage["cached_input"], **self._kw,
            )
        finally:
            # The breadcrumb is retired on EVERY exit path — success, provider error, cancellation.
            # An unretired breadcrumb would resurface later as a phantom unsettled call, which is a
            # measuring instrument lying in the other direction.
            self._c.journal.settle(self._jkey)
            self._jkey = None
        return False  # never suppress the caller's exception
