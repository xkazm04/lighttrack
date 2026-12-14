"""Rendered from mcp/plan.json by `lt mcp new` (operation `getInventory`: GET /store/inventory).
Yours to edit: the handler is a pass-through to the upstream API."""

from typing import Any

from mcp.types import CallToolResult, ToolAnnotations

from ..result import guarded, shaped
from ..tooling import define
from ..upstream import call

NAME = "petstore_get_inventory"

INPUT_SCHEMA: dict[str, Any] = {
    "additionalProperties": False,
    "properties": {
        "response_format": {
            "default": "concise",
            "description": "`concise` returns the fields most tasks need; `detailed` returns everything the API sent.",
            "enum": ["concise", "detailed"],
            "type": "string",
        },
    },
    "type": "object",
}

OUTPUT_SCHEMA: dict[str, Any] = {
    "properties": {
        "available": {
            "description": "Pets for sale.",
            "type": "integer",
        },
        "pending": {
            "description": "Pets with an open order.",
            "type": "integer",
        },
        "sold": {
            "description": "Pets sold.",
            "type": "integer",
        },
    },
    "type": "object",
}


@guarded
async def handle(
    *,
    response_format: str = "concise",
) -> CallToolResult:
    answer = await call(
        method="GET",
        path="/store/inventory",
        auth=["api_key"],
    )
    return shaped(OUTPUT_SCHEMA, answer, response_format)


TOOL = define(
    handle,
    name=NAME,
    title="Count pets by sale status",
    description="Count pets by sale status. Read-only: it does not change anything. No argument is required.",
    input_schema=INPUT_SCHEMA,
    output_schema=OUTPUT_SCHEMA,
    annotations=ToolAnnotations(
        read_only_hint=True,
        destructive_hint=False,
        idempotent_hint=True,
        open_world_hint=True,
    ),
)
