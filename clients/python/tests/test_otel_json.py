"""`JsonSpanExporter` against a canned `/v1/traces` stub: the body is OTLP/JSON the way LightTrack
reads it, the key travels as a bearer header, and a refused or unreachable endpoint is a FAILURE
result rather than an exception.

The spans are plain objects with the SDK's `ReadableSpan` attribute names, so the suite runs on the
standard library alone; one extra case drives the real SDK when `opentelemetry-sdk` is installed.

Run from `clients/python`:  `python -m unittest discover tests`
"""

import contextlib
import http.server
import io
import json
import threading
import unittest
from types import SimpleNamespace as NS

from lighttrack import JsonSpanExporter
from lighttrack.otel_json import SpanExportResult, encode_spans

TRACE_ID = 0x052E5623347C2A941B294454E3E73599
SPAN_ID = 0xB6A081D0FAE2942D
PARENT_ID = 0x6F887E3C7B569C90


class _Stub(http.server.BaseHTTPRequestHandler):
    """Records every POST; answers with the status the test set."""

    def do_POST(self):  # noqa: N802 - the stdlib's name
        length = int(self.headers.get("content-length", 0))
        self.server.seen.append((self.path, dict(self.headers), self.rfile.read(length)))
        body = b'{"partialSuccess":{}}'
        self.send_response(self.server.status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


@contextlib.contextmanager
def stub(status=200):
    server = http.server.HTTPServer(("127.0.0.1", 0), _Stub)
    server.seen = []
    server.status = status
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        yield server, "http://127.0.0.1:%d" % server.server_address[1]
    finally:
        server.shutdown()
        server.server_close()


def tool_span(**overrides):
    """A tools/call SERVER span shaped like the SDK's ReadableSpan."""
    fields = dict(
        name="tools/call petstore_find_pets",
        context=NS(trace_id=TRACE_ID, span_id=SPAN_ID),
        parent=NS(trace_id=TRACE_ID, span_id=PARENT_ID),
        kind=NS(value=1),  # SpanKind.SERVER
        start_time=1797260504439000000,
        end_time=1797260504470850000,
        attributes={
            "mcp.method.name": "tools/call",
            "gen_ai.tool.name": "petstore_find_pets",
            "jsonrpc.request.id": "2",
            "error.type": "tool_error",
            "retry": 2,
            "sampled": True,
            "ratio": 0.5,
            "tags": ["a", "b"],
        },
        status=NS(status_code=NS(value=2), description=None),
        events=[NS(name="exception", timestamp=1797260504460000000, attributes={"x": 1})],
        links=[],
        resource=NS(attributes={"service.name": "petstore-mcp", "service.version": "0.1.0"}),
        instrumentation_scope=NS(name="mcp-python-sdk", version="2.3.0"),
    )
    fields.update(overrides)
    return NS(**fields)


class EncodingTests(unittest.TestCase):
    def test_a_span_encodes_as_otlp_json(self):
        body = encode_spans([tool_span()])
        (rs,) = body["resourceSpans"]
        attrs = {a["key"]: a["value"] for a in rs["resource"]["attributes"]}
        self.assertEqual(attrs["service.name"], {"stringValue": "petstore-mcp"})
        (ss,) = rs["scopeSpans"]
        self.assertEqual(ss["scope"], {"name": "mcp-python-sdk", "version": "2.3.0"})
        (span,) = ss["spans"]
        self.assertEqual(span["traceId"], "052e5623347c2a941b294454e3e73599")
        self.assertEqual(span["spanId"], "b6a081d0fae2942d")
        self.assertEqual(span["parentSpanId"], "6f887e3c7b569c90")
        self.assertEqual(span["kind"], 2, "SDK SERVER (1) is OTLP SPAN_KIND_SERVER (2)")
        self.assertEqual(span["startTimeUnixNano"], "1797260504439000000")
        self.assertEqual(span["endTimeUnixNano"], "1797260504470850000")
        self.assertEqual(span["status"], {"code": 2})
        a = {x["key"]: x["value"] for x in span["attributes"]}
        self.assertEqual(a["retry"], {"intValue": "2"})
        self.assertEqual(a["sampled"], {"boolValue": True})
        self.assertEqual(a["ratio"], {"doubleValue": 0.5})
        self.assertEqual(
            a["tags"], {"arrayValue": {"values": [{"stringValue": "a"}, {"stringValue": "b"}]}}
        )
        self.assertEqual(span["events"][0]["name"], "exception")
        self.assertEqual(span["events"][0]["attributes"], [{"key": "x", "value": {"intValue": "1"}}])
        self.assertNotIn("links", span)

    def test_spans_group_by_resource_then_scope(self):
        other_scope = NS(name="app", version=None)
        other_resource = NS(attributes={"service.name": "other"})
        body = encode_spans(
            [
                tool_span(),
                tool_span(instrumentation_scope=other_scope),
                tool_span(),
                tool_span(resource=other_resource),
            ]
        )
        self.assertEqual(len(body["resourceSpans"]), 2)
        first = body["resourceSpans"][0]["scopeSpans"]
        self.assertEqual([len(s["spans"]) for s in first], [2, 1])
        self.assertEqual(first[1]["scope"], {"name": "app"})

    def test_a_root_span_has_no_parent_id(self):
        (span,) = encode_spans([tool_span(parent=None)])["resourceSpans"][0]["scopeSpans"][0]["spans"]
        self.assertNotIn("parentSpanId", span)


class ExportTests(unittest.TestCase):
    def test_posts_to_v1_traces_with_the_bearer_key(self):
        with stub() as (server, url):
            exporter = JsonSpanExporter(endpoint=url + "/v1/traces", key="lt_ingest_test")
            self.assertEqual(exporter.export([tool_span()]), SpanExportResult.SUCCESS)
        ((path, headers, raw),) = server.seen
        self.assertEqual(path, "/v1/traces")
        headers = {k.lower(): v for k, v in headers.items()}
        self.assertEqual(headers["authorization"], "Bearer lt_ingest_test")
        self.assertEqual(headers["content-type"], "application/json")
        body = json.loads(raw)
        self.assertEqual(body["resourceSpans"][0]["scopeSpans"][0]["spans"][0]["kind"], 2)

    def test_the_endpoint_defaults_to_lighttrack_url(self):
        env = {"LIGHTTRACK_URL": "http://127.0.0.1:8787/", "LIGHTTRACK_KEY": " k "}
        with _env(env):
            exporter = JsonSpanExporter()
        self.assertEqual(exporter.endpoint, "http://127.0.0.1:8787/v1/traces")

    def test_a_refusal_is_a_failure_on_stderr_without_the_key(self):
        err = io.StringIO()
        with stub(status=401) as (_, url), contextlib.redirect_stderr(err):
            exporter = JsonSpanExporter(endpoint=url + "/v1/traces", key="lt_secret_value")
            self.assertEqual(exporter.export([tool_span()]), SpanExportResult.FAILURE)
        self.assertIn("401", err.getvalue())
        self.assertNotIn("lt_secret_value", err.getvalue())

    def test_an_unreachable_endpoint_is_a_failure_not_an_exception(self):
        with stub() as (_, url):
            pass  # closed again: nothing listens on the port now
        with contextlib.redirect_stderr(io.StringIO()):
            exporter = JsonSpanExporter(endpoint=url + "/v1/traces", key="", timeout=2)
            self.assertEqual(exporter.export([tool_span()]), SpanExportResult.FAILURE)

    def test_no_endpoint_and_shutdown_both_refuse_quietly(self):
        with _env({"LIGHTTRACK_URL": ""}):
            self.assertEqual(JsonSpanExporter().export([tool_span()]), SpanExportResult.FAILURE)
        with stub() as (server, url):
            exporter = JsonSpanExporter(endpoint=url + "/v1/traces")
            exporter.shutdown()
            self.assertEqual(exporter.export([tool_span()]), SpanExportResult.FAILURE)
        self.assertEqual(server.seen, [])
        self.assertTrue(exporter.force_flush())


try:
    from opentelemetry.sdk.trace import TracerProvider
    from opentelemetry.sdk.trace.export import SimpleSpanProcessor
    from opentelemetry.trace import SpanKind, StatusCode

    HAVE_SDK = True
except ImportError:
    HAVE_SDK = False


@unittest.skipUnless(HAVE_SDK, "opentelemetry-sdk is not installed")
class SdkTests(unittest.TestCase):
    def test_real_sdk_spans_round_trip_through_the_stub(self):
        with stub() as (server, url):
            provider = TracerProvider()
            provider.add_span_processor(
                SimpleSpanProcessor(JsonSpanExporter(endpoint=url + "/v1/traces", key="k"))
            )
            tracer = provider.get_tracer("mcp-python-sdk", "2.3.0")
            with tracer.start_as_current_span("parent"):
                with tracer.start_as_current_span(
                    "tools/call find", kind=SpanKind.SERVER, attributes={"gen_ai.tool.name": "find"}
                ) as span:
                    span.set_status(StatusCode.ERROR)
            provider.shutdown()
        spans = [
            s
            for (_, _, raw) in server.seen
            for rs in json.loads(raw)["resourceSpans"]
            for ss in rs["scopeSpans"]
            for s in ss["spans"]
        ]
        by_name = {s["name"]: s for s in spans}
        child, parent = by_name["tools/call find"], by_name["parent"]
        self.assertEqual(child["kind"], 2)
        self.assertEqual(parent["kind"], 1)
        self.assertEqual(child["parentSpanId"], parent["spanId"])
        self.assertEqual(child["traceId"], parent["traceId"])
        self.assertEqual(child["status"]["code"], 2)


@contextlib.contextmanager
def _env(values):
    import os

    saved = {k: os.environ.get(k) for k in values}
    os.environ.update(values)
    try:
        yield
    finally:
        for k, v in saved.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v


if __name__ == "__main__":
    unittest.main()
