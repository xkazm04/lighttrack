"""The upstream API client. Credentials come from the environment only: they are never logged,
never echoed in an error, and never appear in a tool description."""

from __future__ import annotations

import base64
import json
import os
import re
import urllib.error
import urllib.parse
import urllib.request
from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass, field
from typing import Any

import anyio.to_thread

from .config import AUTH, BASE_URL_ENV, DEFAULT_BASE_URL

TIMEOUT_S = 30.0


class UpstreamError(Exception):
    """An upstream failure, worded for the model that called the tool: what happened, what to do."""

    def __init__(self, message: str, status: int | None = None) -> None:
        super().__init__(message)
        self.status = status


@dataclass
class Request:
    method: str
    url: str
    headers: dict[str, str]
    body: bytes | None
    timeout: float


@dataclass
class Response:
    status: int
    reason: str
    #: Lower-cased names.
    headers: dict[str, str]
    text: str


@dataclass
class Answer:
    status: int
    #: Parsed JSON, the raw text when it is not JSON, or None for an empty body.
    body: Any
    headers: dict[str, str] = field(default_factory=dict)


Transport = Callable[[Request], Response]


def _urllib(req: Request) -> Response:
    r = urllib.request.Request(req.url, data=req.body, headers=req.headers, method=req.method)
    try:
        with urllib.request.urlopen(r, timeout=req.timeout) as res:
            text = res.read().decode("utf-8", "replace")
            return Response(res.status, res.reason or "", _lower(res.headers.items()), text)
    except urllib.error.HTTPError as e:
        text = e.read().decode("utf-8", "replace")
        return Response(e.code, str(e.reason or ""), _lower(e.headers.items()), text)


_transport: Transport = _urllib


def set_transport(transport: Transport | None) -> None:
    """Swap the transport (tests); None restores urllib."""
    global _transport
    _transport = transport or _urllib


def base_url(env: Mapping[str, str] | None = None) -> str:
    env = os.environ if env is None else env
    url = (env.get(BASE_URL_ENV, "").strip() or DEFAULT_BASE_URL).rstrip("/")
    if not url:
        raise UpstreamError(
            f"{BASE_URL_ENV} is not set and the plan named no base URL; set it and restart."
        )
    return url


async def call(
    *,
    method: str,
    path: str,
    path_params: Mapping[str, Any] | None = None,
    query: Mapping[str, Any] | None = None,
    headers: Mapping[str, Any] | None = None,
    body: Mapping[str, Any] | None = None,
    auth: Sequence[str] = (),
) -> Answer:
    """Call the upstream API. `path` is the template (`/pets/{petId}`); `auth` names schemes in
    `config.AUTH`. A non-2xx answer raises `UpstreamError` with an actionable message."""

    def fill(m: re.Match[str]) -> str:
        v = (path_params or {}).get(m.group(1))
        if v is None or v == "":
            raise UpstreamError(f"Missing required path parameter '{m.group(1)}' for {method} {path}.")
        return urllib.parse.quote(_text(v), safe="")

    url = base_url() + re.sub(r"\{([^}]+)\}", fill, path)
    pairs: list[tuple[str, str]] = []
    for k, v in (query or {}).items():
        for item in v if isinstance(v, list) else [v]:
            if item is not None:
                pairs.append((k, _text(item)))
    sent = {"accept": "application/json"}
    sent.update({k: _text(v) for k, v in (headers or {}).items() if v is not None})
    for scheme_id in auth:
        scheme = AUTH.get(scheme_id)
        if scheme is not None:
            _apply_auth(scheme, sent, pairs)
    if pairs:
        url += ("&" if "?" in url else "?") + urllib.parse.urlencode(pairs)
    data = None
    if body is not None:
        data = json.dumps({k: v for k, v in body.items() if v is not None}).encode("utf-8")
        sent["content-type"] = "application/json"

    req = Request(method, url, sent, data, TIMEOUT_S)
    try:
        res = await anyio.to_thread.run_sync(_transport, req)
    except Exception as e:
        origin = urllib.parse.urlsplit(url)
        raise UpstreamError(
            f"Could not reach the API at {origin.scheme}://{origin.netloc} ({e}). "
            f"Check {BASE_URL_ENV} and the network, then retry."
        ) from None
    parsed = _parse(res.text)
    if not 200 <= res.status < 300:
        raise UpstreamError(_failure(method, path, res), res.status)
    return Answer(res.status, parsed, res.headers)


def _apply_auth(s: Mapping[str, str], headers: dict[str, str], query: list[tuple[str, str]]) -> None:
    secret = os.environ.get(s["env"], "").strip()
    if not secret:
        raise UpstreamError(
            f"{s['env']} is not set. The server needs it to call the API; set it in the server's "
            "environment and restart."
        )
    kind, name = s.get("kind"), s.get("name")
    if kind == "api_key" and s.get("in") == "query" and name:
        query.append((name, secret))
    elif kind == "api_key" and name:
        headers[name.lower()] = secret
    elif kind == "http" and s.get("scheme") == "basic":
        headers["authorization"] = "Basic " + base64.b64encode(secret.encode()).decode()
    else:
        headers["authorization"] = "Bearer " + secret


def _failure(method: str, path: str, res: Response) -> str:
    what = f"{method} {path} answered {res.status} {res.reason}".strip()
    detail = res.text.strip()[:300]
    said = f": {detail}" if detail else "."
    if res.status in (401, 403):
        return f"{what}. The credential was refused; check the key the server was started with."
    if res.status == 404:
        return f"{what}{said} Check the id or path arguments."
    if res.status == 429:
        after = res.headers.get("retry-after")
        return f"{what}: rate limited." + (f" Retry after {after} seconds." if after else " Retry later.")
    if res.status >= 500:
        return f"{what}. The API failed; retry later."
    return f"{what}{said} Fix the arguments and call again."


def _parse(text: str) -> Any:
    if not text.strip():
        return None
    try:
        return json.loads(text)
    except ValueError:
        return text


def _text(v: Any) -> str:
    # JSON spelling for booleans, as the API documents them, not Python's `True`.
    if isinstance(v, bool):
        return "true" if v else "false"
    return str(v)


def _lower(items: Any) -> dict[str, str]:
    return {str(k).lower(): str(v) for k, v in items}
