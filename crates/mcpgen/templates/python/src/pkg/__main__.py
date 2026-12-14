"""Wiring only: telemetry, the server, stdio. Diagnostics go to stderr; stdout is the protocol."""

from __future__ import annotations

import os
import sys

from .config import SERVER
from .server import create_server
from .telemetry import start_telemetry


def main() -> None:
    telemetry = start_telemetry()
    server = create_server()
    where = f", reporting tool calls to {os.environ['LIGHTTRACK_URL']}" if telemetry else ""
    print(f"{SERVER['name']} {SERVER['version']} on stdio{where}", file=sys.stderr)
    try:
        server.run("stdio")
    except KeyboardInterrupt:
        pass
    finally:
        # Flush the last batch: the client closing stdin is the usual way a stdio server stops.
        if telemetry is not None:
            telemetry.shutdown()


if __name__ == "__main__":
    main()
