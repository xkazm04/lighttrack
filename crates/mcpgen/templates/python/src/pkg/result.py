"""Turning an upstream answer into a tool result, and any failure into `isError` with a message the
model can act on. JSON-RPC errors are left to the SDK (unknown method, malformed request)."""

from __future__ import annotations

import functools
import json
from collections.abc import Awaitable, Callable
from typing import Any, Literal, ParamSpec

from mcp.types import CallToolResult, TextContent

from .upstream import Answer, UpstreamError
from .validation import validator

Format = Literal["concise", "detailed"]
P = ParamSpec("P")


def ok(structured: dict[str, Any]) -> CallToolResult:
    text = json.dumps(structured, ensure_ascii=False, separators=(",", ":"))
    return CallToolResult(content=[TextContent(type="text", text=text)], structured_content=structured)


def fail(message: str) -> CallToolResult:
    return CallToolResult(content=[TextContent(type="text", text=message)], is_error=True)


def guarded(
    handler: Callable[P, Awaitable[CallToolResult]],
) -> Callable[P, Awaitable[CallToolResult]]:
    """Run a handler so every failure becomes an `isError` result, never a raised error."""

    @functools.wraps(handler)
    async def wrapper(*args: P.args, **kwargs: P.kwargs) -> CallToolResult:
        try:
            return await handler(*args, **kwargs)
        except UpstreamError as e:
            return fail(str(e))
        except Exception as e:
            return fail(f"The tool failed unexpectedly: {e}")

    return wrapper


def shaped(
    schema: dict[str, Any],
    answer: Answer,
    response_format: Format | None = "concise",
    *,
    next: str | None = None,
) -> CallToolResult:
    """Shape an answer to the tool's output schema. `concise` keeps only the schema's fields;
    `detailed` keeps everything the API sent, once the schema's fields have passed the schema.
    `next` names the body field or response header carrying the next page's cursor."""
    raw = answer.body
    if raw is None:
        data: dict[str, Any] = {"ok": True}
    elif isinstance(raw, list):
        data = {"items": raw}
    elif isinstance(raw, dict):
        data = dict(raw)
    else:
        data = {"value": raw}
    if next:
        cursor = data.get(next)
        if cursor is None:
            cursor = answer.headers.get(next.lower())
        if isinstance(cursor, str) and cursor:
            data["nextCursor"] = cursor
    concise = prune(schema, data)
    errors = sorted(validator(schema).iter_errors(concise), key=lambda e: list(e.absolute_path))
    if errors:
        where = ".".join(str(p) for p in errors[0].absolute_path)
        return fail(
            f"The API's answer did not match this tool's output schema ({len(errors)} issue(s), "
            f"first at '{where}'). The server needs updating."
        )
    out = data if response_format == "detailed" else concise
    # The MCP-facing cursor survives `concise` even when the output schema does not declare it.
    if "nextCursor" in data:
        out["nextCursor"] = data["nextCursor"]
    return ok(out)


def prune(schema: Any, value: Any) -> Any:
    """`value` with the properties `schema` does not declare removed, at every depth; a schema
    that allows additional properties keeps them."""
    if not isinstance(schema, dict):
        return value
    if isinstance(value, dict) and isinstance(schema.get("properties"), dict):
        props = schema["properties"]
        extra = schema.get("additionalProperties")
        keep_extra = extra is True or isinstance(extra, dict)
        return {
            k: prune(props[k], v) if k in props else v
            for k, v in value.items()
            if k in props or keep_extra
        }
    if isinstance(value, list) and isinstance(schema.get("items"), dict):
        return [prune(schema["items"], v) for v in value]
    return value
