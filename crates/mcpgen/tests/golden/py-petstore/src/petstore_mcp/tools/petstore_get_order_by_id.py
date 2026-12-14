"""Rendered from mcp/plan.json by `lt mcp new` (operation `getOrderById`: GET /store/orders/{orderId}).
Yours to edit: the handler is a pass-through to the upstream API."""

from typing import Any

from mcp.types import CallToolResult, ToolAnnotations

from ..result import guarded, shaped
from ..tooling import define
from ..upstream import call

NAME = "petstore_get_order_by_id"

INPUT_SCHEMA: dict[str, Any] = {
    "additionalProperties": False,
    "properties": {
        "order_id": {
            "description": "The order's id.",
            "type": "string",
        },
        "response_format": {
            "default": "concise",
            "description": "`concise` returns the fields most tasks need; `detailed` returns everything the API sent.",
            "enum": ["concise", "detailed"],
            "type": "string",
        },
    },
    "required": ["order_id"],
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
    order_id: str,
    response_format: str = "concise",
) -> CallToolResult:
    answer = await call(
        method="GET",
        path="/store/orders/{orderId}",
        path_params={"orderId": order_id},
        auth=["api_key"],
    )
    return shaped(OUTPUT_SCHEMA, answer, response_format)


TOOL = define(
    handle,
    name=NAME,
    title="Get one order by its id",
    description="Get one order by its id. Read-only: it does not change anything. Requires `order_id`.",
    input_schema=INPUT_SCHEMA,
    output_schema=OUTPUT_SCHEMA,
    annotations=ToolAnnotations(
        read_only_hint=True,
        destructive_hint=False,
        idempotent_hint=True,
        open_world_hint=True,
    ),
)
