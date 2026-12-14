"""Rendered from mcp/plan.json by `lt mcp new` (operation `findPets`: GET /pets).
Yours to edit: the handler is a pass-through to the upstream API."""

from typing import Any

from mcp.types import CallToolResult, ToolAnnotations

from ..result import guarded, shaped
from ..tooling import define
from ..upstream import call

NAME = "petstore_find_pets"

INPUT_SCHEMA: dict[str, Any] = {
    "additionalProperties": False,
    "properties": {
        "cursor": {
            "description": "Opaque cursor from a previous call's `nextCursor`; omit for the first page.",
            "type": "string",
        },
        "limit": {
            "default": 50,
            "description": "Maximum pets per page.",
            "maximum": 200,
            "type": "integer",
        },
        "response_format": {
            "default": "concise",
            "description": "`concise` returns the fields most tasks need; `detailed` returns everything the API sent.",
            "enum": ["concise", "detailed"],
            "type": "string",
        },
        "status": {
            "description": "Where the pet is in the sale process.",
            "enum": ["available", "pending", "sold"],
            "type": "string",
        },
        "tag": {
            "description": "Only pets carrying this tag.",
            "type": "string",
        },
    },
    "type": "object",
}

OUTPUT_SCHEMA: dict[str, Any] = {
    "properties": {
        "items": {
            "items": {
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
            },
            "type": "array",
        },
        "nextCursor": {
            "description": "Pass as `cursor` to get the next page; absent on the last page.",
            "type": "string",
        },
        "next_cursor": {
            "description": "Cursor for the next page; absent on the last.",
            "type": "string",
        },
    },
    "required": ["items"],
    "type": "object",
}


@guarded
async def handle(
    *,
    cursor: str | None = None,
    limit: int = 50,
    response_format: str = "concise",
    status: str | None = None,
    tag: str | None = None,
) -> CallToolResult:
    answer = await call(
        method="GET",
        path="/pets",
        query={"status": status, "tag": tag, "limit": limit, "cursor": cursor},
        auth=["api_key"],
    )
    return shaped(OUTPUT_SCHEMA, answer, response_format, next="next_cursor")


TOOL = define(
    handle,
    name=NAME,
    title="Find pets in the store by status or tag",
    description="Find pets in the store by status or tag. Lists pets, newest first. Filter by sale status or by tag; both filters combine with AND. Read-only: it does not change anything. Returns one page; when the result has `nextCursor`, call again with it as `cursor` for the next page. No argument is required.",
    input_schema=INPUT_SCHEMA,
    output_schema=OUTPUT_SCHEMA,
    annotations=ToolAnnotations(
        read_only_hint=True,
        destructive_hint=False,
        idempotent_hint=True,
        open_world_hint=True,
    ),
)
