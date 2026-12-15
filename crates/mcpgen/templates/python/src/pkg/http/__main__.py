"""Wiring only: the server over Streamable HTTP on MCP_HTTP_HOST:MCP_HTTP_PORT (127.0.0.1:8789), an
OAuth resource server when MCP_AUTH_ISSUER is set. stdio stays the default entry. Diagnostics go to
stderr (uvicorn's access log is off: it would print to stdout)."""

from __future__ import annotations

import os
import sys

import uvicorn

from ..config import SERVER
from ..server import TOOLS
from ..telemetry import start_telemetry
from .app import http_app
from .auth import JwtVerifier, remote_keys
from .config import http_config


def main() -> None:
    try:
        cfg = http_config(os.environ, TOOLS)
    except ValueError as e:
        print(e, file=sys.stderr)
        sys.exit(1)
    oauth = cfg.oauth
    verifier = JwtVerifier(oauth.issuer, cfg.resource, remote_keys(oauth.jwks_url)) if oauth else None
    app = http_app(cfg, verifier)
    telemetry = start_telemetry()
    auth = f"OAuth resource server for {oauth.issuer}" if oauth else "no authentication (read-only tools, loopback)"
    where = f", reporting tool calls to {os.environ['LIGHTTRACK_URL']}" if telemetry else ""
    print(f"{SERVER['name']} {SERVER['version']} on {cfg.resource}, {auth}{where}", file=sys.stderr)
    try:
        uvicorn.run(app, host=cfg.host, port=cfg.port, log_level="warning", access_log=False)
    finally:
        if telemetry is not None:
            telemetry.shutdown()


if __name__ == "__main__":
    main()
