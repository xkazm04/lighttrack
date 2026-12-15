"""Wiring only: the eval harness (lane 2) on MCP_EVAL_HOST:MCP_EVAL_PORT, loopback by default. Point
a LightTrack spec's `http:` target at http://127.0.0.1:8788/eval. Diagnostics go to stderr."""

from __future__ import annotations

import os
import sys

from ..config import SERVER
from .endpoint import eval_server, refuse_host


def main() -> None:
    host = os.environ.get("MCP_EVAL_HOST", "").strip() or "127.0.0.1"
    port = int(os.environ.get("MCP_EVAL_PORT", "").strip() or 8788)
    refused = refuse_host(host)
    if refused:
        print(refused, file=sys.stderr)
        sys.exit(1)
    server = eval_server(host, port)
    model = os.environ.get("MCP_EVAL_MODEL", "unset")
    print(f"{SERVER['name']} eval harness on http://{host}:{port}/eval (model {model})", file=sys.stderr)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()


if __name__ == "__main__":
    main()
