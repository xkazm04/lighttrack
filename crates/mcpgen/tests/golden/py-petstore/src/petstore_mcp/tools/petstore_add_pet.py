"""Rendered from mcp/plan.json by `lt mcp new` (operation `addPet`: POST /pets).
Yours to edit: the handler is a pass-through to the upstream API."""

from typing import Any

from mcp.types import CallToolResult, ToolAnnotations

from ..result import guarded, shaped
from ..tooling import define
from ..upstream import call

NAME = "petstore_add_pet"

INPUT_SCHEMA: dict[str, Any] = {
    "additionalProperties": False,
    "properties": {
        "name": {
            "description": "The pet's name.",
            "type": "string",
        },
        "status": {
            "description": "Where the pet is in the sale process.",
            "enum": ["available", "pending", "sold"],
            "type": "string",
        },
        "tag": {
            "description": "A free-text tag, e.g. a breed.",
            "type": "string",
        },
    },
    "required": ["name"],
    "type": "object",
}

OUTPUT_SCHEMA: dict[str, Any] = {
    "properties": {
        "id": {
            "description": "The pet's id.",
            "type": "string",
        },
        "name": {
            "description": "The pet's name.",
            "type": "string",
        },
        "status": {
            "description": "Where the pet is in the sale process.",
            "enum": ["available", "pending", "sold"],
            "type": "string",
        },
        "tag": {
            "description": "A free-text tag, e.g. a breed.",
            "type": "string",
        },
    },
    "required": ["id", "name", "status"],
    "type": "object",
}


@guarded
async def handle(
    *,
    name: str,
    status: str | None = None,
    tag: str | None = None,
) -> CallToolResult:
    answer = await call(
        method="POST",
        path="/pets",
        body={"name": name, "status": status, "tag": tag},
        auth=["api_key"],
    )
    return shaped(OUTPUT_SCHEMA, answer)


TOOL = define(
    handle,
    name=NAME,
    title="Add a pet to the store",
    description="Add a pet to the store. It changes data on the server. Requires `name`.",
    input_schema=INPUT_SCHEMA,
    output_schema=OUTPUT_SCHEMA,
    annotations=ToolAnnotations(
        read_only_hint=False,
        destructive_hint=False,
        idempotent_hint=False,
        open_world_hint=True,
    ),
)
