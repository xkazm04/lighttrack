"""Arguments are checked against the tool's published `inputSchema` before the SDK sees them.

`MCPServer` derives a pydantic model from each handler's signature, and that model ignores
arguments it does not know: a model that misspells `pet_id` as `petId` would get a silent default
instead of an error. The schema the server publishes is the plan's own (`additionalProperties:
false`, enums, bounds), so this middleware enforces exactly that schema and answers a violation
with an `isError` result the model can correct, the way the SDK answers its own validation errors.
"""

from __future__ import annotations

from collections.abc import Iterable
from typing import Any

from jsonschema.protocols import Validator
from jsonschema.validators import validator_for
from mcp.server.mcpserver.tools import Tool
from mcp.types import CallToolResult, TextContent

MAX_REPORTED = 3

_compiled: dict[int, Validator] = {}


def validator(schema: dict[str, Any]) -> Validator:
    """A compiled validator for `schema` (a module-level constant, so it is cached by identity)."""
    v = _compiled.get(id(schema))
    if v is None:
        cls = validator_for(schema)
        cls.check_schema(schema)
        v = _compiled[id(schema)] = cls(schema)
    return v


class StrictArguments:
    """Server middleware: reject a `tools/call` whose arguments break the tool's input schema."""

    def __init__(self, tools: Iterable[Tool]) -> None:
        self._schemas = {t.name: validator(t.parameters) for t in tools}

    async def __call__(self, ctx: Any, call_next: Any) -> Any:
        params = ctx.params if isinstance(ctx.params, dict) else None
        if ctx.method == "tools/call" and params is not None:
            name = params.get("name")
            check = self._schemas.get(name) if isinstance(name, str) else None
            if check is not None:
                args = params.get("arguments")
                args = {} if args is None else args
                errors = sorted(check.iter_errors(args), key=lambda e: (list(e.absolute_path), e.message))
                if errors:
                    return _invalid(name, errors)
        return await call_next(ctx)


def _invalid(tool: str, errors: list[Any]) -> CallToolResult:
    lines = []
    for e in errors[:MAX_REPORTED]:
        where = ".".join(str(p) for p in e.absolute_path)
        lines.append(f"`{where}`: {e.message}" if where else e.message)
    more = len(errors) - MAX_REPORTED
    tail = f" (and {more} more)" if more > 0 else ""
    text = f"Invalid arguments for {tool}: " + "; ".join(lines) + tail + ". Fix them and call again."
    return CallToolResult(content=[TextContent(type="text", text=text)], is_error=True)
