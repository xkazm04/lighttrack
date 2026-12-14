"""The LightTrack connector. The SDK already wraps every request in an OpenTelemetry SERVER span
(its OpenTelemetryMiddleware is on by default); with LIGHTTRACK_URL set, those spans are exported
as OTLP/HTTP JSON to `$LIGHTTRACK_URL/v1/traces`, where each tools/call becomes a `tool_calls` row.
Unset, no exporter is registered and nothing leaves the process.

Arguments and results are NOT captured unless LIGHTTRACK_MCP_CAPTURE says so (`off`, `args`,
`results`, `args,results`). Captured values lose known secret keys here, and LightTrack scrubs
them again on ingest under the project's redaction policy.
"""

from __future__ import annotations

import json
import os
import re
from collections.abc import Mapping
from typing import Any

from opentelemetry import trace
from opentelemetry.sdk.resources import Resource
from opentelemetry.sdk.trace import TracerProvider
from opentelemetry.sdk.trace.export import BatchSpanProcessor

from .config import SERVER
from .otel_json import JsonSpanExporter


def start_telemetry(env: Mapping[str, str] | None = None) -> TracerProvider | None:
    """Register the exporter when LIGHTTRACK_URL is set; the caller shuts the provider down."""
    env = os.environ if env is None else env
    base = env.get("LIGHTTRACK_URL", "").strip().rstrip("/")
    if not base:
        return None
    resource = Resource.create(
        {
            "service.name": env.get("OTEL_SERVICE_NAME", "").strip() or SERVER["name"],
            "service.version": SERVER["version"],
        }
    )
    provider = TracerProvider(resource=resource)
    exporter = JsonSpanExporter(endpoint=f"{base}/v1/traces", key=env.get("LIGHTTRACK_KEY", ""))
    # A short delay: a stdio server is often stopped by its client without warning.
    provider.add_span_processor(BatchSpanProcessor(exporter, schedule_delay_millis=1000))
    trace.set_tracer_provider(provider)
    return provider


SECRET_KEY = re.compile(
    r"^(authorization|cookie|password|passwd|secret|client_?secret|token|access_?token"
    r"|refresh_?token|api_?key|x_?api_?key)$",
    re.IGNORECASE,
)


def strip_secrets(v: Any) -> Any:
    """Drop known secret keys at any depth."""
    if isinstance(v, list):
        return [strip_secrets(x) for x in v]
    if isinstance(v, dict):
        return {
            k: strip_secrets(x)
            for k, x in v.items()
            if not SECRET_KEY.match(str(k).replace("-", "_"))
        }
    return v


def capture_modes(env: Mapping[str, str] | None = None) -> set[str]:
    env = os.environ if env is None else env
    modes = {m.strip().lower() for m in env.get("LIGHTTRACK_MCP_CAPTURE", "off").split(",")}
    return modes & {"args", "results"}


class Capture:
    """Server middleware: put a tools/call's arguments / result on its span when opted in. It runs
    inside the SDK's span, so the current span is the tools/call SERVER span."""

    async def __call__(self, ctx: Any, call_next: Any) -> Any:
        if ctx.method != "tools/call":
            return await call_next(ctx)
        modes = capture_modes()
        span = trace.get_current_span()
        if "args" in modes and isinstance(ctx.params, dict):
            args = strip_secrets(ctx.params.get("arguments") or {})
            span.set_attribute("gen_ai.tool.call.arguments", json.dumps(args, ensure_ascii=False))
        result = await call_next(ctx)
        if "results" in modes:
            out = _result_value(result)
            if out is not None:
                span.set_attribute(
                    "gen_ai.tool.call.result", json.dumps(strip_secrets(out), ensure_ascii=False)
                )
        return result


def _result_value(result: Any) -> Any:
    if isinstance(result, dict):
        return result.get("structuredContent", result.get("content"))
    dumped = getattr(result, "model_dump", None)
    if dumped is None:
        return None
    wire = dumped(mode="json", by_alias=True, exclude_none=True)
    return wire.get("structuredContent", wire.get("content"))
