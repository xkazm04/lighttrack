"""Rendered from mcp/plan.json by `lt mcp new` (operation `placeOrder`: POST /store/orders).
Yours to edit: the handler is a pass-through to the upstream API."""

from typing import Any

from mcp.types import CallToolResult, ToolAnnotations

from ..result import guarded, shaped
from ..tooling import define
from ..upstream import call

NAME = "petstore_place_order"

INPUT_SCHEMA: dict[str, Any] = {
    "additionalProperties": False,
    "properties": {
        "pet_id": {
            "description": "The pet to order.",
            "type": "string",
        },
        "quantity": {
            "description": "How many.",
            "minimum": 1,
            "type": "integer",
        },
    },
    "required": ["pet_id", "quantity"],
    "type": "object",
}

OUTPUT_SCHEMA: dict[str, Any] = {
    "properties": {
        "id": {
            "description": "The order's id.",
            "type": "string",
        },
        "pet_id": {
            "description": "The pet being ordered.",
            "type": "string",
        },
        "quantity": {
            "description": "How many.",
            "minimum": 1,
            "type": "integer",
        },
        "status": {
            "description": "The order's state.",
            "enum": ["placed", "approved", "delivered"],
            "type": "string",
        },
    },
    "required": ["id", "pet_id", "quantity", "status"],
    "type": "object",
}


@guarded
async def handle(
    *,
    pet_id: str,
    quantity: int,
) -> CallToolResult:
    answer = await call(
        method="POST",
        path="/store/orders",
        body={"pet_id": pet_id, "quantity": quantity},
        auth=["api_key"],
    )
    return shaped(OUTPUT_SCHEMA, answer)


TOOL = define(
    handle,
    name=NAME,
    title="Place an order for a pet",
    description="Place an order for a pet. It changes data on the server. Requires `pet_id`, `quantity`.",
    input_schema=INPUT_SCHEMA,
    output_schema=OUTPUT_SCHEMA,
    annotations=ToolAnnotations(
        read_only_hint=False,
        destructive_hint=False,
        idempotent_hint=False,
        open_world_hint=True,
    ),
)
