"""`python scripts/catalog.py`: ask the server for tools/list in-process and write it as a LightTrack
tool catalog (`lighttrack-tool-catalog/1`) to evals/mcp/tools.json, the file `lt mcp lint`,
`lt mcp evals init` and a spec's `tools_file` read."""

from __future__ import annotations

import json
import sys
from datetime import datetime, timezone
from pathlib import Path

import anyio
from mcp import Client

from petstore_mcp.config import PROTOCOL_VERSION, SERVER
from petstore_mcp.server import create_server

OUT = Path("evals/mcp/tools.json")


async def main() -> None:
    async with Client(create_server()) as client:
        tools = (await client.list_tools()).tools
    now = datetime.now(timezone.utc)
    catalog = {
        "schema": "lighttrack-tool-catalog/1",
        "server": {"name": SERVER["name"], "version": SERVER["version"]},
        "protocol_version": PROTOCOL_VERSION,
        "captured_at": now.strftime("%Y-%m-%dT%H:%M:%S.") + f"{now.microsecond // 1000:03d}Z",
        "tools": [entry(t) for t in tools],
    }
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(json.dumps(catalog, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"wrote {OUT.as_posix()} ({len(tools)} tools)", file=sys.stderr)


def entry(t) -> dict:
    out = {"name": t.name}
    if t.title:
        out["title"] = t.title
    out["description"] = t.description or ""
    out["input_schema"] = t.input_schema
    if t.output_schema is not None:
        out["output_schema"] = t.output_schema
    a = t.annotations
    out["annotations"] = {
        "read_only": a.read_only_hint if a else None,
        "destructive": a.destructive_hint if a else None,
        "idempotent": a.idempotent_hint if a else None,
        "open_world": a.open_world_hint if a else None,
    }
    return out


if __name__ == "__main__":
    anyio.run(main)
