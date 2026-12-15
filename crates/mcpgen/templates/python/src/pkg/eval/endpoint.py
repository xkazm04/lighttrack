"""The eval harness as a LightTrack HTTP target: POST /eval with {input, expected?, system_prompt?}
answers {output, usage}, where `output` is the transcript as JSON text. `expected` is ignored on
purpose: the target contract sends the reference, and a harness that showed it to the model would be
graded on the answer key. With LIGHTTRACK_HTTP_TARGET_SECRET set, a request must carry
X-LightTrack-Signature: sha256=<HMAC of the body>, as lt-runner sends it."""

from __future__ import annotations

import hashlib
import hmac
import json
import os
from collections.abc import Mapping
from functools import partial
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any

import anyio

from .harness import run_case

MAX_BODY = 1 << 20
LOOPBACK = {"127.0.0.1", "::1", "localhost"}


def signature(secret: str, body: bytes) -> str:
    return "sha256=" + hmac.new(secret.encode(), body, hashlib.sha256).hexdigest()


def refuse_host(host: str, env: Mapping[str, str] | None = None) -> str | None:
    """Why the harness must not listen on `host`, if it must not: off loopback it needs the secret."""
    env = os.environ if env is None else env
    if host in LOOPBACK or env.get("LIGHTTRACK_HTTP_TARGET_SECRET", "").strip():
        return None
    return (
        f"refusing to listen on {host}: every request spends model calls, so off loopback the "
        "harness needs LIGHTTRACK_HTTP_TARGET_SECRET"
    )


def eval_server(host: str, port: int, env: Mapping[str, str] | None = None) -> ThreadingHTTPServer:
    env = os.environ if env is None else env
    return ThreadingHTTPServer((host, port), partial(_Handler, env))


class _Handler(BaseHTTPRequestHandler):
    def __init__(self, env: Mapping[str, str], *args: Any) -> None:
        self.env = env
        super().__init__(*args)

    def log_message(self, format: str, *args: Any) -> None:  # stderr, quietly
        pass

    def do_GET(self) -> None:
        self._send(404, {"error": "POST /eval only"})

    def do_POST(self) -> None:
        if self.path.split("?", 1)[0] != "/eval":
            return self._send(404, {"error": "POST /eval only"})
        size = int(self.headers.get("content-length") or 0)
        if size > MAX_BODY:
            return self._send(413, {"error": f"the body is over {MAX_BODY} bytes"})
        body = self.rfile.read(size)
        secret = self.env.get("LIGHTTRACK_HTTP_TARGET_SECRET", "").strip()
        if secret:
            got = self.headers.get("x-lighttrack-signature") or ""
            if not hmac.compare_digest(got.encode(), signature(secret, body).encode()):
                return self._send(401, {"error": "missing or wrong X-LightTrack-Signature"})
        try:
            req = json.loads(body.decode("utf-8"))
        except ValueError:
            return self._send(400, {"error": "the body is not JSON"})
        if not isinstance(req, dict) or not isinstance(req.get("input"), str):
            return self._send(400, {"error": "`input` must be a string"})
        prompt = req.get("system_prompt") if isinstance(req.get("system_prompt"), str) else None
        try:
            r = anyio.run(partial(run_case, req["input"], system_prompt=prompt, env=self.env))
        except Exception as e:
            return self._send(502, {"error": str(e)})
        self._send(200, {"output": json.dumps(r["transcript"], ensure_ascii=False), "usage": r["usage"]})

    def _send(self, status: int, body: Any) -> None:
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
