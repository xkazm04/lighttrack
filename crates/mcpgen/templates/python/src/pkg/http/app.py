"""The HTTP face as an ASGI app: the MCP endpoint (the SDK's stateless Streamable HTTP, which also
answers clients that still send `initialize`), its RFC 9728 Protected Resource Metadata and bearer
gate when OAuth is on, and a guard in front of every route that checks Host and Origin (DNS
rebinding) before anything else runs."""

from __future__ import annotations

import json
from urllib.parse import urlsplit

from mcp.server.auth.provider import TokenVerifier
from mcp.server.auth.settings import AuthSettings
from mcp.server.transport_security import TransportSecuritySettings
from starlette.applications import Starlette
from starlette.types import Receive, Scope, Send

from ..server import create_server
from .config import HttpConfig


def http_app(cfg: HttpConfig, verifier: TokenVerifier | None = None) -> Guard:
    if cfg.oauth is not None and verifier is None:
        raise ValueError("OAuth is configured but no token verifier was given")
    auth = None
    if cfg.oauth is not None:
        auth = AuthSettings(
            issuer_url=cfg.oauth.issuer,
            resource_server_url=cfg.resource,
            required_scopes=cfg.oauth.scopes or None,
            validate_token_resource=True,
        )
    server = create_server(token_verifier=verifier if auth else None, auth=auth)
    app = server.streamable_http_app(
        streamable_http_path=cfg.path,
        stateless_http=True,
        host=cfg.host,
        # Host and Origin are checked by the guard, for every route; the SDK's check would only
        # cover the MCP endpoint, after the bearer gate.
        transport_security=TransportSecuritySettings(enable_dns_rebinding_protection=False),
    )
    return Guard(app, cfg.hosts, cfg.origins)


class Guard:
    """403 for a Host, or a present Origin, whose hostname is not allowed (port-agnostic)."""

    def __init__(self, app: Starlette, hosts: list[str], origins: list[str]):
        self.app = app
        self.hosts = set(hosts)
        self.origins = set(origins)

    async def __call__(self, scope: Scope, receive: Receive, send: Send) -> None:
        if scope["type"] == "http":
            headers = {k.decode("latin-1").lower(): v.decode("latin-1") for k, v in scope["headers"]}
            why = self._refused(headers.get("host"), headers.get("origin"))
            if why:
                await _forbidden(send, why)
                return
        await self.app(scope, receive, send)

    def _refused(self, host: str | None, origin: str | None) -> str | None:
        if _hostname("//" + (host or "")) not in self.hosts:
            return "Invalid Host header"
        if origin is not None and _hostname(origin) not in self.origins:
            return "Invalid Origin header"
        return None


def _hostname(url: str) -> str | None:
    try:
        h = urlsplit(url).hostname
    except ValueError:
        return None
    if not h:
        return None
    return f"[{h}]" if ":" in h else h


async def _forbidden(send: Send, message: str) -> None:
    body = json.dumps({"jsonrpc": "2.0", "id": None, "error": {"code": -32000, "message": message}}).encode()
    await send(
        {
            "type": "http.response.start",
            "status": 403,
            "headers": [(b"content-type", b"application/json"), (b"content-length", str(len(body)).encode())],
        }
    )
    await send({"type": "http.response.body", "body": body})
