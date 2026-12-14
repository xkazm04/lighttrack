"""Building a tool that publishes the plan's schemas exactly as written.

`Tool.from_function` derives the published schemas from the handler's signature (pydantic adds
titles and `anyOf` nulls, and drops `additionalProperties: false`). The plan's schemas are what the
evals and the lint were written against, so they replace the derived ones; `StrictArguments`
enforces the input schema, and the handler's typed keyword arguments receive the values.
"""

from __future__ import annotations

from collections.abc import Awaitable, Callable
from typing import Any

from mcp.server.mcpserver.tools import Tool
from mcp.types import CallToolResult, ToolAnnotations


def define(
    handler: Callable[..., Awaitable[CallToolResult]],
    *,
    name: str,
    description: str,
    input_schema: dict[str, Any],
    output_schema: dict[str, Any],
    annotations: ToolAnnotations,
    title: str | None = None,
) -> Tool:
    tool = Tool.from_function(
        handler, name=name, title=title, description=description, annotations=annotations
    )
    tool.parameters = input_schema
    tool.fn_metadata.output_schema = output_schema
    return tool
