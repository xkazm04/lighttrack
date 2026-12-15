"""The HTTP entry's configuration and the refusals that keep it safe. Pure: it reads an environment
and the registered tools' annotations, and returns a config or raises saying why not.

MF-SEC-02 at run time: a tool that is not `readOnlyHint: true` is never served over HTTP without
OAuth, and nothing is served off loopback without it, since anyone who can reach the port would
spend this server's upstream credential.
"""

from __future__ import annotations

import re
from collections.abc import Iterable, Mapping
from dataclasses import dataclass, field
from urllib.parse import urlsplit

from ..config import OAUTH_SCOPES

LOOPBACK = ["localhost", "127.0.0.1", "[::1]"]


@dataclass(frozen=True)
class OAuthConfig:
    issuer: str  # compared exactly with each token's `iss`
    jwks_url: str
    scopes: list[str]  # every token must carry all of these


@dataclass(frozen=True)
class HttpConfig:
    host: str
    port: int
    resource: str  # the MCP endpoint's canonical URL: the tokens' audience and the metadata's `resource`
    path: str  # where the MCP endpoint is served
    hosts: list[str] = field(default_factory=list)  # hostnames accepted in Host, and in Origin
    origins: list[str] = field(default_factory=list)
    oauth: OAuthConfig | None = None


def is_loopback(hostname: str) -> bool:
    h = hostname[1:-1] if hostname.startswith("[") and hostname.endswith("]") else hostname
    return h in ("localhost", "::1") or re.fullmatch(r"127\.\d+\.\d+\.\d+", h) is not None


def mutating_tools(tools: Iterable[object]) -> list[str]:
    """Tools that can change something: everything not declared `readOnlyHint: true`."""
    names = []
    for t in tools:
        annotations = getattr(t, "annotations", None)
        if getattr(annotations, "read_only_hint", None) is not True:
            names.append(getattr(t, "name"))
    return names


def http_config(env: Mapping[str, str], tools: Iterable[object]) -> HttpConfig:
    host = env.get("MCP_HTTP_HOST", "").strip() or "127.0.0.1"
    raw_port = env.get("MCP_HTTP_PORT", "").strip() or "8789"
    if not raw_port.isdigit() or int(raw_port) > 65535:
        raise ValueError(f"MCP_HTTP_PORT must be a port number, got {raw_port}")
    port = int(raw_port)
    loopback = is_loopback(host)
    bracketed = f"[{host}]" if ":" in host else host
    resource = env.get("MCP_RESOURCE_URL", "").strip() or f"http://{bracketed}:{port}/mcp"
    parts = _absolute("MCP_RESOURCE_URL", resource)
    if parts.fragment:
        raise ValueError("MCP_RESOURCE_URL must not carry a #fragment")
    hostname = _hostname(parts)

    oauth = None
    issuer = env.get("MCP_AUTH_ISSUER", "").strip()
    if issuer:
        _secure("MCP_AUTH_ISSUER", issuer)
        jwks = env.get("MCP_AUTH_JWKS_URL", "").strip()
        if not jwks:
            raise ValueError(
                "MCP_AUTH_ISSUER is set but MCP_AUTH_JWKS_URL is not: tokens are verified against "
                "the authorization server's published keys"
            )
        _secure("MCP_AUTH_JWKS_URL", jwks)
        _secure("MCP_RESOURCE_URL", resource)
        listed = env.get("MCP_AUTH_SCOPES", "").strip()
        scopes = re.split(r"[\s,]+", listed) if listed else list(OAUTH_SCOPES)
        oauth = OAuthConfig(issuer=issuer, jwks_url=jwks, scopes=[s for s in scopes if s])
    else:
        mutating = mutating_tools(tools)
        if mutating:
            them = "it" if len(mutating) == 1 else "them"
            raise ValueError(
                f"MF-SEC-02: refusing to serve {', '.join(mutating)} over HTTP without authentication; "
                f"anyone who can reach the port could call {them}. Set MCP_AUTH_ISSUER and "
                "MCP_AUTH_JWKS_URL (an OAuth authorization server), or use stdio."
            )
        if not loopback or not is_loopback(hostname):
            where = f"serve {resource}" if loopback else f"listen on {host}"
            raise ValueError(
                f"refusing to {where} without authentication: anyone who can reach it would spend "
                "this server's upstream credential. Set MCP_AUTH_ISSUER and MCP_AUTH_JWKS_URL, or "
                "keep it on 127.0.0.1."
            )
    hosts = list(dict.fromkeys([*(LOOPBACK if loopback else []), hostname]))
    extra = [o.strip() for o in env.get("MCP_ALLOWED_ORIGINS", "").split(",") if o.strip()]
    return HttpConfig(
        host=host,
        port=port,
        resource=resource,
        path=parts.path or "/",
        hosts=hosts,
        origins=list(dict.fromkeys([*hosts, *extra])),
        oauth=oauth,
    )


def _absolute(name: str, value: str):
    parts = urlsplit(value)
    if parts.scheme not in ("http", "https") or not parts.hostname:
        raise ValueError(f"{name} must be an absolute http(s) URL, got {value}")
    return parts


def _hostname(parts) -> str:
    h = parts.hostname or ""
    return f"[{h}]" if ":" in h else h


def _secure(name: str, value: str) -> None:
    parts = _absolute(name, value)
    if parts.scheme != "https" and not is_loopback(_hostname(parts)):
        raise ValueError(f"{name} must be https unless it is loopback, got {value}")
