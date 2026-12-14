"""An OpenTelemetry span exporter that speaks OTLP/HTTP **JSON**, with the standard library only.

The Python OTel SDK ships OTLP exporters for protobuf (HTTP and gRPC) and none for JSON, and
LightTrack's `/v1/traces` accepts JSON only. This module closes that gap:

    from opentelemetry import trace
    from opentelemetry.sdk.trace import TracerProvider
    from opentelemetry.sdk.trace.export import BatchSpanProcessor
    from lighttrack.otel_json import JsonSpanExporter

    provider = TracerProvider()
    provider.add_span_processor(BatchSpanProcessor(JsonSpanExporter()))  # LIGHTTRACK_URL / _KEY
    trace.set_tracer_provider(provider)

It encodes the SDK's `ReadableSpan` objects (anything with the same attributes works, which is how
the tests run without the SDK installed) and POSTs them with `urllib`. Export never raises: a
refused or unreachable endpoint is a `FAILURE` result and one line on stderr, because telemetry
must not take down the process it observes. The key is sent as a header and never printed.

`opentelemetry-sdk` is optional. When it is importable the exporter subclasses its `SpanExporter`
and returns its `SpanExportResult`; otherwise a stand-in enum with the same members is used.
"""

from __future__ import annotations

import enum
import json
import os
import sys
import urllib.error
import urllib.request
from typing import Any, Dict, Iterable, List, Mapping, Optional, Sequence, Tuple

try:  # pragma: no cover - which branch runs depends on the environment
    from opentelemetry.sdk.trace.export import SpanExporter as _Base
    from opentelemetry.sdk.trace.export import SpanExportResult
except ImportError:  # pragma: no cover
    _Base = object  # type: ignore[misc,assignment]

    class SpanExportResult(enum.Enum):  # type: ignore[no-redef]
        SUCCESS = 0
        FAILURE = 1


__all__ = ["JsonSpanExporter", "SpanExportResult", "encode_spans"]

DEFAULT_TIMEOUT_S = 10.0


class JsonSpanExporter(_Base):  # type: ignore[misc,valid-type]
    """Export spans as one OTLP/JSON `ExportTraceServiceRequest` per batch.

    `endpoint` defaults to `$LIGHTTRACK_URL/v1/traces` and `key` to `$LIGHTTRACK_KEY` (sent as
    `authorization: Bearer <key>`). Extra `headers` are added as given.
    """

    def __init__(
        self,
        endpoint: Optional[str] = None,
        key: Optional[str] = None,
        headers: Optional[Mapping[str, str]] = None,
        timeout: float = DEFAULT_TIMEOUT_S,
    ) -> None:
        if endpoint is None:
            base = os.environ.get("LIGHTTRACK_URL", "").strip().rstrip("/")
            endpoint = base + "/v1/traces" if base else ""
        self._endpoint = endpoint
        key = os.environ.get("LIGHTTRACK_KEY", "") if key is None else key
        self._headers = {"content-type": "application/json"}
        if key.strip():
            self._headers["authorization"] = "Bearer " + key.strip()
        self._headers.update(headers or {})
        self._timeout = timeout
        self._closed = False

    @property
    def endpoint(self) -> str:
        return self._endpoint

    def export(self, spans: Sequence[Any]) -> "SpanExportResult":
        if self._closed or not self._endpoint:
            return SpanExportResult.FAILURE
        if not spans:
            return SpanExportResult.SUCCESS
        try:
            body = json.dumps(encode_spans(spans), separators=(",", ":")).encode("utf-8")
        except (TypeError, ValueError) as e:
            _warn("could not encode %d span(s): %s" % (len(spans), e))
            return SpanExportResult.FAILURE
        req = urllib.request.Request(self._endpoint, data=body, headers=self._headers, method="POST")
        try:
            with urllib.request.urlopen(req, timeout=self._timeout) as res:
                res.read()
                return SpanExportResult.SUCCESS
        except urllib.error.HTTPError as e:
            _warn("%s answered %d; %d span(s) dropped" % (self._endpoint, e.code, len(spans)))
        except (urllib.error.URLError, OSError) as e:
            _warn("could not reach %s (%s); %d span(s) dropped" % (self._endpoint, e, len(spans)))
        return SpanExportResult.FAILURE

    def shutdown(self) -> None:
        self._closed = True

    def force_flush(self, timeout_millis: int = 30000) -> bool:
        # Nothing is buffered here: the span processor owns batching.
        return True


def encode_spans(spans: Iterable[Any]) -> Dict[str, Any]:
    """The OTLP/JSON body for `spans`: grouped by resource, then by instrumentation scope."""
    by_resource: Dict[Any, Tuple[Any, Dict[Any, Tuple[Any, List[Dict[str, Any]]]]]] = {}
    for span in spans:
        resource = getattr(span, "resource", None)
        scope = getattr(span, "instrumentation_scope", None) or getattr(
            span, "instrumentation_info", None
        )
        _, scopes = by_resource.setdefault(_identity(resource), (resource, {}))
        _, bucket = scopes.setdefault(_identity(scope), (scope, []))
        bucket.append(_span(span))
    out = []
    for resource, scopes in by_resource.values():
        entry: Dict[str, Any] = {
            "resource": {"attributes": _attributes(getattr(resource, "attributes", None))},
            "scopeSpans": [
                {"scope": _scope(scope), "spans": encoded} for scope, encoded in scopes.values()
            ],
        }
        out.append(entry)
    return {"resourceSpans": out}


def _identity(obj: Any) -> Any:
    if obj is None:
        return None
    attrs = getattr(obj, "attributes", None)
    return (
        getattr(obj, "name", None),
        getattr(obj, "version", None),
        tuple(sorted((str(k), repr(v)) for k, v in dict(attrs or {}).items())),
    )


def _scope(scope: Any) -> Dict[str, Any]:
    if scope is None:
        return {}
    out: Dict[str, Any] = {"name": getattr(scope, "name", "") or ""}
    version = getattr(scope, "version", None)
    if version:
        out["version"] = version
    return out


def _span(span: Any) -> Dict[str, Any]:
    ctx = span.context
    out: Dict[str, Any] = {
        "traceId": "%032x" % ctx.trace_id,
        "spanId": "%016x" % ctx.span_id,
        "name": span.name,
        "kind": _kind(getattr(span, "kind", None)),
        "startTimeUnixNano": str(span.start_time or 0),
        "endTimeUnixNano": str(span.end_time or span.start_time or 0),
        "attributes": _attributes(getattr(span, "attributes", None)),
        "status": _status(getattr(span, "status", None)),
    }
    parent = getattr(span, "parent", None)
    if parent is not None and getattr(parent, "span_id", 0):
        out["parentSpanId"] = "%016x" % parent.span_id
    events = [
        {
            "timeUnixNano": str(getattr(e, "timestamp", 0) or 0),
            "name": e.name,
            "attributes": _attributes(getattr(e, "attributes", None)),
        }
        for e in getattr(span, "events", None) or ()
    ]
    if events:
        out["events"] = events
    links = [
        {
            "traceId": "%032x" % link.context.trace_id,
            "spanId": "%016x" % link.context.span_id,
            "attributes": _attributes(getattr(link, "attributes", None)),
        }
        for link in getattr(span, "links", None) or ()
    ]
    if links:
        out["links"] = links
    return out


def _kind(kind: Any) -> int:
    # The SDK's SpanKind counts from INTERNAL = 0; OTLP counts from UNSPECIFIED = 0, INTERNAL = 1.
    value = getattr(kind, "value", kind)
    return int(value) + 1 if isinstance(value, int) else 0


def _status(status: Any) -> Dict[str, Any]:
    if status is None:
        return {}
    code = getattr(status, "status_code", None)
    value = getattr(code, "value", code)
    out: Dict[str, Any] = {"code": int(value) if isinstance(value, int) else 0}
    message = getattr(status, "description", None)
    if message:
        out["message"] = message
    return out


def _attributes(attrs: Optional[Mapping[str, Any]]) -> List[Dict[str, Any]]:
    return [{"key": str(k), "value": _any_value(v)} for k, v in dict(attrs or {}).items()]


def _any_value(v: Any) -> Dict[str, Any]:
    # bool before int: `True` is an int in Python. 64-bit ints travel as strings in OTLP/JSON.
    if isinstance(v, bool):
        return {"boolValue": v}
    if isinstance(v, int):
        return {"intValue": str(v)}
    if isinstance(v, float):
        return {"doubleValue": v}
    if isinstance(v, str):
        return {"stringValue": v}
    if isinstance(v, bytes):
        return {"stringValue": v.decode("utf-8", "replace")}
    if isinstance(v, (list, tuple)):
        return {"arrayValue": {"values": [_any_value(x) for x in v]}}
    return {"stringValue": str(v)}


def _warn(message: str) -> None:
    print("lighttrack.otel_json: " + message, file=sys.stderr)
