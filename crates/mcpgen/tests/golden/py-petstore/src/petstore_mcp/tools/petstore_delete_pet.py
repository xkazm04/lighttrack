"""Rendered from mcp/plan.json by `lt mcp new` (operation `deletePet`: DELETE /pets/{petId}).
Yours to edit: the handler is a pass-through to the upstream API."""

from typing import Any

from mcp.types import CallToolResult, ToolAnnotations

from ..result import guarded, shaped
from ..tooling import define
from ..upstream import call

NAME = "petstore_delete_pet"

INPUT_SCHEMA: dict[str, Any] = {
    "additionalProperties": False,
    "properties": {
        "pet_id": {
            "description": "The pet's id.",
            "type": "string",
        },
    },
    "required": ["pet_id"],
    "type": "object",
}

OUTPUT_SCHEMA: dict[str, Any] = {
    "properties": {
        "ok": {
            "type": "boolean",
        },
    },
    "required": ["ok"],
    "type": "object",
}


@guarded
async def handle(
    *,
    pet_id: str,
) -> CallToolResult:
    answer = await call(
        method="DELETE",
        path="/pets/{petId}",
        path_params={"petId": pet_id},
        auth=["api_key"],
    )
    return shaped(OUTPUT_SCHEMA, answer)


TOOL = define(
    handle,
    name=NAME,
    title="Delete a pet from the store",
    description="Delete a pet from the store. Destructive: it deletes or overwrites data and cannot be undone. Requires `pet_id`.",
    input_schema=INPUT_SCHEMA,
    output_schema=OUTPUT_SCHEMA,
    annotations=ToolAnnotations(
        read_only_hint=False,
        destructive_hint=True,
        idempotent_hint=True,
        open_world_hint=True,
    ),
)
