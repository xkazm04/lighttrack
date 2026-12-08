"""One-line auto-instrumentation for the official OpenAI / Anthropic / Gemini SDKs.

Monkey-patch the provider clients so *every* call is captured automatically — model, token usage,
latency, and full trace linkage — instead of hand-writing a `track*` per call. Two entry points:

    import lighttrack.auto                  # zero-config: patch every installed SDK globally

    from lighttrack import wrap
    client = wrap(OpenAI())                  # explicit: instrument one client instance (drop-in)

Trace context is propagated with `contextvars`: calls inside a `with trace():` block share one
`trace_id`, and calls inside a nested `with span():` get its id as their `parent_span_id`, so they
feed straight into the trace view. A call with no active trace becomes its own single-span trace.

Best-effort, like the rest of the client: instrumentation never breaks the host call. The provider's
own exception still propagates (and is recorded as a failed span); telemetry failures are swallowed.
"""

from __future__ import annotations

import contextlib
import contextvars
import inspect
import time
import uuid
from typing import Any, Callable, List, Optional, Tuple

from .client import LightTrack, _extract_anthropic, _extract_gemini, _extract_openai
from .normalize import error_facts

Extract = Callable[[Any], Tuple[Optional[str], int, int, Optional[int]]]

# ---- trace context ---------------------------------------------------------

_trace_id: "contextvars.ContextVar[Optional[str]]" = contextvars.ContextVar(
    "lighttrack_trace_id", default=None
)
class _SpanFrame:
    """The active logical span. Its FIRST recorded call *owns* the span — it is emitted with
    `span_id == id`, parenting to the enclosing span — and later calls in the same span become that
    call's children (`parent_span_id == id`). This makes the span tree real (multi-level) without
    emitting synthetic zero-cost events to stand in for the span itself."""

    __slots__ = ("id", "parent_id", "owned")

    def __init__(self, id: str, parent_id: Optional[str]) -> None:
        self.id = id
        self.parent_id = parent_id
        self.owned = False


_span_frame: "contextvars.ContextVar[Optional[_SpanFrame]]" = contextvars.ContextVar(
    "lighttrack_span_frame", default=None
)


def _new_id() -> str:
    return uuid.uuid4().hex


def current_trace_id() -> Optional[str]:
    """The trace id auto-instrumented calls will use right now (None if no trace is open)."""
    return _trace_id.get()


def current_span_id() -> Optional[str]:
    """The id of the active logical span (None at trace root). Calls inside it either own it (the
    first) or nest under it (subsequent)."""
    frame = _span_frame.get()
    return frame.id if frame else None


@contextlib.contextmanager
def trace(trace_id: Optional[str] = None):
    """Open a trace: every auto-instrumented call inside shares this `trace_id`. Nestable; a fresh
    trace resets the span stack. Yields the resolved trace id."""
    tok = _trace_id.set(trace_id or _new_id())
    ftok = _span_frame.set(None)
    try:
        yield _trace_id.get()
    finally:
        _span_frame.reset(ftok)
        _trace_id.reset(tok)


@contextlib.contextmanager
def span(span_id: Optional[str] = None):
    """Open a logical span: auto-instrumented calls inside nest under it in the trace tree. Nested
    spans chain — an inner span's parent is the enclosing span. Starts a trace if none is open.
    Yields the span id."""
    sid = span_id or _new_id()
    enclosing = _span_frame.get()
    frame = _SpanFrame(sid, enclosing.id if enclosing else None)
    ttok = _trace_id.set(_trace_id.get() or _new_id())
    ftok = _span_frame.set(frame)
    try:
        yield sid
    finally:
        _span_frame.reset(ftok)
        _trace_id.reset(ttok)


_use_case_var: "contextvars.ContextVar[Optional[str]]" = contextvars.ContextVar(
    "lighttrack_use_case", default=None
)


@contextlib.contextmanager
def use_case(name: str):
    """Name the use-case of every auto-instrumented call inside (`summarize`, `triage`, ...): the
    key the server's per-use-case caps and the LLM-overview rollup are scoped by. Nestable; the
    innermost wins."""
    tok = _use_case_var.set(name)
    try:
        yield name
    finally:
        _use_case_var.reset(tok)


def _use_case_name(kwargs: dict, default: Optional[str]) -> Optional[str]:
    """The use-case of the call about to be made, removing the per-call `lt_name` kwarg so the
    provider SDK never sees it. Precedence: `lt_name=` on the call, then an enclosing
    `use_case(...)`, then the `name` the client was wrapped with."""
    per_call = kwargs.pop("lt_name", None)
    return per_call or _use_case_var.get() or default or None


def _span_ids() -> Tuple[str, Optional[str]]:
    """The `(span_id, parent_span_id)` for the next recorded call, per the ownership rule: the first
    call in a span claims the span id (parenting to the enclosing span); later calls get a fresh id
    parented to the span. Outside any span the call is a standalone root."""
    frame = _span_frame.get()
    if frame is None:
        return _new_id(), None
    if not frame.owned:
        frame.owned = True
        return frame.id, frame.parent_id
    return _new_id(), frame.id


# ---- default client --------------------------------------------------------

_default: Optional[LightTrack] = None


def _get_default_client() -> LightTrack:
    global _default
    if _default is None:
        _default = LightTrack()
    return _default


# ---- call tracking ---------------------------------------------------------

def _ms(t0: float) -> int:
    return int((time.perf_counter() - t0) * 1000)


class _InFlight:
    """What was decided when a call STARTED: its place in the trace, and its journal breadcrumb.

    Identity is minted at the start, not at the end, so the breadcrumb a crash leaves behind and the
    event a completion sends are the SAME span rather than two accounts of one call.
    """

    __slots__ = ("trace_id", "span_id", "parent_span_id", "key", "name", "event_id")

    def __init__(self, trace_id: str, span_id: str, parent_span_id: Optional[str],
                 key: Optional[int], name: Optional[str] = None,
                 event_id: Optional[str] = None) -> None:
        self.trace_id = trace_id
        self.span_id = span_id
        self.parent_span_id = parent_span_id
        self.key = key
        #: The use-case this call belongs to, and the id the admission gate drew its ticket with.
        self.name = name
        self.event_id = event_id


def _begin(lt: LightTrack, provider: str, operation: str, model: Optional[str],
           name: Optional[str] = None, event_id: Optional[str] = None) -> _InFlight:
    """Claim the call's trace identity and write its crash-surviving breadcrumb, BEFORE the provider
    call runs.

    Without this, an auto-instrumented call was recorded only after the provider returned or raised,
    so a process killed mid-call left no record of it at all — the identical defect `Span` had, on
    the path most users actually take (`import lighttrack.auto` instruments everything). Never
    raises: a journal that broke a host call would be worse than the gap it closes.
    """
    sid, psid = _span_ids()
    trace_id = current_trace_id() or _new_id()
    key = None
    try:
        key = lt.journal.begin({
            "p": provider, "m": model, "op": operation,
            "n": name, "tr": trace_id, "sp": sid, "ps": psid,
        })
    except Exception:
        pass
    return _InFlight(trace_id, sid, psid, key, name, event_id)


def _record(lt: LightTrack, provider: str, extract: Extract, operation: str,
            fallback_model: Optional[str], latency_ms: int, resp: Any,
            error: Optional[BaseException], flight: _InFlight) -> None:
    """Emit one span for a (possibly failed) provider call. Never raises."""
    try:
        model, inp, out, cached = fallback_model, None, None, None
        if resp is not None:
            m, inp, out, cached = extract(resp)
            model = m or fallback_model
        facts = error_facts(error) if error is not None else {}
        lt.track(
            provider, model,
            input_tokens=inp, output_tokens=out, cached_input=cached,
            operation=operation, latency_ms=latency_ms, name=flight.name, event_id=flight.event_id,
            status="error" if error is not None else None,
            error=str(error) if error is not None else None,
            error_type=facts.get("type"), error_status=facts.get("status"),
            trace_id=flight.trace_id,
            span_id=flight.span_id,
            parent_span_id=flight.parent_span_id,
        )
    except Exception:
        pass  # instrumentation must never break the host app


def _fallback_model(args: tuple, kwargs: dict, instance: Any) -> Optional[str]:
    return (
        kwargs.get("model")
        or getattr(instance, "model_name", None)  # google.generativeai.GenerativeModel
        or getattr(instance, "model", None)
    )


def _wrap(lt: LightTrack, fn: Callable, provider: str, extract: Extract, operation: str,
          *, takes_self: bool, default_name: Optional[str] = None) -> Callable:
    """Wrap `fn` (an unbound class method when `takes_self`, else a bound instance method) so each call
    is timed and tracked. Preserves sync vs. async."""
    is_async = inspect.iscoroutinefunction(fn)

    def fallback(args: tuple, kwargs: dict) -> Optional[str]:
        instance = args[0] if takes_self and args else None
        call_args = args[1:] if takes_self else args
        return _fallback_model(call_args, kwargs, instance)

    if is_async:
        async def awrapper(*args: Any, **kwargs: Any) -> Any:
            use = _use_case_name(kwargs, default_name)
            eid = lt.gate(use)  # pre-spend admission — see the sync branch below
            t0 = time.perf_counter()
            flight = _begin(lt, provider, operation, fallback(args, kwargs), use, eid)
            try:
                resp = await fn(*args, **kwargs)
            except BaseException as e:  # noqa: BLE001 - record then re-raise
                _record(lt, provider, extract, operation, fallback(args, kwargs), _ms(t0), None, e, flight)
                raise
            finally:
                lt.journal.settle(flight.key)
            _record(lt, provider, extract, operation, fallback(args, kwargs), _ms(t0), resp, None, flight)
            return resp

        wrapper: Callable = awrapper
    else:
        def wrapper(*args: Any, **kwargs: Any) -> Any:  # type: ignore[misc]
            # Pre-spend admission, before a single token is bought. A no-op unless the client was
            # constructed with `enforce`; it raises BudgetExceeded rather than returning a fake
            # response, because a wrapper that swallowed the call and answered None would corrupt
            # the host app's control flow far worse than a refusal it can catch.
            use = _use_case_name(kwargs, default_name)
            eid = lt.gate(use)
            t0 = time.perf_counter()
            flight = _begin(lt, provider, operation, fallback(args, kwargs), use, eid)
            try:
                resp = fn(*args, **kwargs)
            except BaseException as e:  # noqa: BLE001 - record then re-raise
                _record(lt, provider, extract, operation, fallback(args, kwargs), _ms(t0), None, e, flight)
                raise
            finally:
                lt.journal.settle(flight.key)
            _record(lt, provider, extract, operation, fallback(args, kwargs), _ms(t0), resp, None, flight)
            return resp

    wrapper._lighttrack_wrapped = True  # type: ignore[attr-defined]
    wrapper._lighttrack_original = fn  # type: ignore[attr-defined]
    return wrapper


# ---- class-level patching (global instrument) ------------------------------

_PATCHED: List[Tuple[Any, str, Callable]] = []


def _patch_class(cls: Any, attr: str, lt: LightTrack, provider: str, extract: Extract, operation: str) -> None:
    original = getattr(cls, attr, None)
    if not callable(original) or getattr(original, "_lighttrack_wrapped", False):
        return
    wrapped = _wrap(lt, original, provider, extract, operation, takes_self=True)
    try:
        setattr(cls, attr, wrapped)
        _PATCHED.append((cls, attr, original))
    except Exception:
        pass


def _patch_instance(obj: Any, attr: str, lt: LightTrack, provider: str, extract: Extract, operation: str,
                    name: Optional[str] = None) -> None:
    if obj is None:
        return
    bound = getattr(obj, attr, None)
    if not callable(bound) or getattr(bound, "_lighttrack_wrapped", False):
        return
    wrapped = _wrap(lt, bound, provider, extract, operation, takes_self=False, default_name=name)
    try:
        setattr(obj, attr, wrapped)
    except Exception:
        pass


def _instrument_openai(lt: LightTrack) -> None:
    for mod, names, op in (
        ("openai.resources.chat.completions", ("Completions", "AsyncCompletions"), "chat"),
        ("openai.resources.responses", ("Responses", "AsyncResponses"), "chat"),
        ("openai.resources.embeddings", ("Embeddings", "AsyncEmbeddings"), "embedding"),
    ):
        try:
            m = __import__(mod, fromlist=list(names))
            for n in names:
                _patch_class(getattr(m, n), "create", lt, "openai", _extract_openai, op)
        except Exception:
            pass


def _instrument_anthropic(lt: LightTrack) -> None:
    try:
        m = __import__("anthropic.resources.messages", fromlist=["Messages", "AsyncMessages"])
        for n in ("Messages", "AsyncMessages"):
            _patch_class(getattr(m, n), "create", lt, "anthropic", _extract_anthropic, "chat")
    except Exception:
        pass


def _instrument_gemini(lt: LightTrack) -> None:
    try:  # new SDK: google-genai
        m = __import__("google.genai.models", fromlist=["Models", "AsyncModels"])
        for n in ("Models", "AsyncModels"):
            _patch_class(getattr(m, n), "generate_content", lt, "google", _extract_gemini, "chat")
    except Exception:
        pass
    try:  # legacy SDK: google-generativeai
        m = __import__("google.generativeai", fromlist=["GenerativeModel"])
        _patch_class(m.GenerativeModel, "generate_content", lt, "google", _extract_gemini, "chat")
    except Exception:
        pass


_PROVIDERS = {"openai": _instrument_openai, "anthropic": _instrument_anthropic, "google": _instrument_gemini}
_PROVIDER_ALIASES = {"gemini": "google", "claude": "anthropic", "oai": "openai"}


def instrument(lt: Optional[LightTrack] = None, *, providers: Optional[List[str]] = None) -> LightTrack:
    """Monkey-patch the installed provider SDK classes so every client auto-tracks. Idempotent and
    best-effort (missing SDKs are skipped). `providers` optionally restricts the set. Returns the
    client used (the env-configured default unless one is passed)."""
    lt = lt or _get_default_client()
    want = providers or list(_PROVIDERS)
    for p in want:
        fn = _PROVIDERS.get(_PROVIDER_ALIASES.get(p.lower(), p.lower()))
        if fn:
            fn(lt)
    return lt


def uninstrument() -> None:
    """Restore every class method patched by `instrument` (chiefly for tests)."""
    while _PATCHED:
        cls, attr, original = _PATCHED.pop()
        try:
            setattr(cls, attr, original)
        except Exception:
            pass


# ---- instance-level wrapping (explicit, safest) ----------------------------

def wrap(client: Any, lt: Optional[LightTrack] = None, *, name: Optional[str] = None) -> Any:
    """Auto-instrument a single OpenAI / Anthropic / Gemini SDK client *instance*, leaving every other
    client untouched. Returns the same object so it stays a drop-in: `client = wrap(OpenAI())`.

    `name` is the use-case every call through this client is recorded (and cap-scoped) under; an
    enclosing `use_case(...)` or a per-call `lt_name=` overrides it."""
    lt = lt or _get_default_client()
    chat = getattr(client, "chat", None)
    if chat is not None:  # openai
        _patch_instance(getattr(chat, "completions", None), "create", lt, "openai", _extract_openai, "chat", name)
    _patch_instance(getattr(client, "responses", None), "create", lt, "openai", _extract_openai, "chat", name)
    _patch_instance(getattr(client, "embeddings", None), "create", lt, "openai", _extract_openai, "embedding", name)
    _patch_instance(getattr(client, "messages", None), "create", lt, "anthropic", _extract_anthropic, "chat", name)
    _patch_instance(getattr(client, "models", None), "generate_content", lt, "google", _extract_gemini, "chat", name)
    if hasattr(client, "model_name"):  # legacy google.generativeai.GenerativeModel
        _patch_instance(client, "generate_content", lt, "google", _extract_gemini, "chat", name)
    return client


auto_instrument = instrument
