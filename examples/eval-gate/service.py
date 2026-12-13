"""A stand-in for "your service": a support-ticket router behind one HTTP endpoint.

LightTrack's `http` target POSTs each case as {"input": ..., "expected"?: ..., "system_prompt"?: ...}
and reads back {"output": "..."}. This router answers with JSON text naming the queue a ticket
belongs in, so the example's rubric is two deterministic checks and the whole gate costs nothing.

    python service.py                       # the good build, on 127.0.0.1:8765
    SUPPORT_BOT_MODE=bad python service.py  # a "refactor" that lost the billing and account rules
    PORT=9000 python service.py

Stdlib only. It never reads `expected` - a target that answers from the reference answer measures
nothing.
"""

import json
import os
from http.server import BaseHTTPRequestHandler, HTTPServer

RULES = [
    ("cancellation", ["cancel"]),
    ("billing", ["charged", "refund", "invoice", "payment"]),
    ("account", ["password", "log in", "login", "two-factor", "2fa"]),
    ("shipping", ["package", "tracking", "delivery", "arrived"]),
]


def route(ticket, mode):
    text = ticket.lower()
    for queue, words in RULES:
        if mode == "bad" and queue in ("billing", "account"):
            continue  # the regression this example's gate is there to catch
        if any(w in text for w in words):
            return queue
    return "general"


class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        if self.path != "/answer":
            self.send_error(404)
            return
        length = int(self.headers.get("content-length", 0))
        try:
            case = json.loads(self.rfile.read(length) or b"{}")
        except ValueError:
            self.send_error(400, "body is not JSON")
            return
        mode = os.environ.get("SUPPORT_BOT_MODE", "good")
        answer = {"answer": route(str(case.get("input", "")), mode)}
        body = json.dumps({"output": json.dumps(answer)}).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, fmt, *args):
        pass  # keep the CI log to the gate's own output


if __name__ == "__main__":
    port = int(os.environ.get("PORT", "8765"))
    mode = os.environ.get("SUPPORT_BOT_MODE", "good")
    print(f"support router ({mode}) on http://127.0.0.1:{port}/answer", flush=True)
    HTTPServer(("127.0.0.1", port), Handler).serve_forever()
