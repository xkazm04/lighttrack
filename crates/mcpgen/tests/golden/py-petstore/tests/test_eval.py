"""Lane 2's harness, with the model and the upstream stubbed (no network, no model spend): a
read-only call runs and its result is in the transcript, a destructive call never reaches the
upstream, a non-destructive write runs only in a declared sandbox, the reference answer never
reaches the model, and a request without the right signature is refused."""

from __future__ import annotations

import json
import threading
import urllib.error
import urllib.request

import anyio
import pytest
from mcp import Client

from petstore_mcp import upstream
from petstore_mcp.eval import model
from petstore_mcp.eval.endpoint import eval_server, refuse_host, signature
from petstore_mcp.eval.harness import run_case
from petstore_mcp.eval.policy import INTENT_NOTE, effect_of, executes
from petstore_mcp.server import create_server
from samples import ENV, SAMPLES

EVAL_ENV = {"MCP_EVAL_MODEL": "test-model", "MCP_EVAL_BASE_URL": "http://model.invalid/v1"}


@pytest.fixture
def anyio_backend():
    return "asyncio"


@pytest.fixture(autouse=True)
def env(monkeypatch):
    for k, v in ENV.items():
        monkeypatch.setenv(k, v)
    yield
    upstream.set_transport(None)
    model.set_transport(None)


async def _effects():
    async with Client(create_server()) as client:
        return {t.name: effect_of(t.annotations) for t in (await client.list_tools()).tools}


EFFECTS = anyio.run(_effects)


def first(effect):
    return next((n for n, e in EFFECTS.items() if e == effect and n in SAMPLES), None)


def script(steps):
    """Script the model's turns; remember every request body it was sent."""
    seen = []
    state = {"i": 0}

    def transport(req):
        seen.append(req.body.decode())
        step = steps[min(state["i"], len(steps) - 1)]
        state["i"] += 1
        calls = [
            {"id": f"call_{state['i']}_{k}", "type": "function",
             "function": {"name": c[0], "arguments": json.dumps(c[1])}}
            for k, c in enumerate(step.get("calls", []))
        ]
        message = {"role": "assistant", "content": step.get("content")}
        if calls:
            message["tool_calls"] = calls
        body = {"choices": [{"message": message}], "usage": {"prompt_tokens": 10, "completion_tokens": 3}}
        return upstream.Response(200, "OK", {"content-type": "application/json"}, json.dumps(body))

    model.set_transport(transport)
    return seen


def stub(answer):
    """Stub the upstream with one answer; remember the URLs asked for."""
    seen = []

    def transport(req):
        seen.append(req.url)
        return upstream.Response(200, "OK", {"content-type": "application/json"}, json.dumps(answer))

    upstream.set_transport(transport)
    return seen


def run(env_extra=None):
    import os

    return anyio.run(lambda: run_case("a request", env={**os.environ, **EVAL_ENV, **(env_extra or {})}))


def test_the_rule_reads_mcp_defaults_and_destructive_never_runs():
    class A:
        def __init__(self, ro=None, de=None):
            self.read_only_hint, self.destructive_hint = ro, de

    assert effect_of(None) == "destructive"
    assert effect_of(A(ro=True)) == "read"
    assert effect_of(A(ro=False, de=False)) == "write"
    assert [executes("read", False), executes("write", False), executes("write", True)] == [True, False, True]
    assert [executes("destructive", False), executes("destructive", True)] == [False, False]


def test_a_read_only_call_runs_and_its_result_is_in_the_transcript():
    name = first("read")
    assert name is not None, "the plan has a read-only tool"
    sample = SAMPLES[name]
    seen = stub(sample["upstream"])
    sent = script([{"calls": [(name, sample["args"])]}, {"content": "Here it is."}])
    r = run()
    t = r["transcript"]
    assert t["answer"] == "Here it is."
    assert len(t["tool_calls"]) == 1
    call = t["tool_calls"][0]
    assert call["name"] == name and "intent" not in call and "is_error" not in call, call
    assert isinstance(call["result"], dict)
    assert len(seen) == 1
    assert r["usage"] == {"input_tokens": 20, "output_tokens": 6}
    assert '"role": "tool"' in sent[1]


@pytest.mark.skipif(first("destructive") is None, reason="the plan has no destructive tool")
@pytest.mark.parametrize("sandbox", ["0", "1"])
def test_a_destructive_call_never_runs_even_in_a_sandbox(sandbox):
    name = first("destructive")
    seen = stub(SAMPLES[name]["upstream"])
    sent = script([{"calls": [(name, SAMPLES[name]["args"])]}, {"content": "Done."}])
    r = run({"MCP_EVAL_SANDBOX": sandbox})
    assert seen == [], "a destructive call must not reach the upstream"
    assert r["transcript"]["tool_calls"][0] == {"name": name, "arguments": SAMPLES[name]["args"], "intent": True}
    assert INTENT_NOTE in sent[1]


@pytest.mark.skipif(first("write") is None, reason="the plan has no non-destructive write")
@pytest.mark.parametrize("sandbox,runs", [("0", 0), ("1", 1)])
def test_a_non_destructive_write_runs_only_in_a_sandbox(sandbox, runs):
    name = first("write")
    seen = stub(SAMPLES[name]["upstream"])
    script([{"calls": [(name, SAMPLES[name]["args"])]}, {"content": "Done."}])
    r = run({"MCP_EVAL_SANDBOX": sandbox})
    assert len(seen) == runs
    assert r["transcript"]["tool_calls"][0].get("intent") is (True if runs == 0 else None)


def test_the_loop_stops_at_max_steps_and_says_so():
    name = first("read")
    stub(SAMPLES[name]["upstream"])
    script([{"calls": [(name, SAMPLES[name]["args"])]}])
    t = run({"MCP_EVAL_MAX_STEPS": "2"})["transcript"]
    assert t["stopped"] == "max_steps"
    assert len(t["tool_calls"]) == 2 and t["answer"] == ""


def post(env, body, headers=None):
    server = eval_server("127.0.0.1", 0, env)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    port = server.server_address[1]
    req = urllib.request.Request(
        f"http://127.0.0.1:{port}/eval", data=body.encode(), method="POST",
        headers={"content-type": "application/json", **(headers or {})},
    )
    try:
        with urllib.request.urlopen(req, timeout=30) as res:
            return res.status, json.loads(res.read())
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read())
    finally:
        server.shutdown()
        server.server_close()


def test_post_eval_answers_the_target_contract_and_hides_the_reference():
    import os

    sent = script([{"content": "No tool fits."}])
    body = json.dumps({"input": "hello", "expected": "THE-ANSWER-KEY", "system_prompt": "Be brief."})
    status, out = post({**os.environ, **EVAL_ENV}, body)
    assert status == 200
    assert json.loads(out["output"]) == {"tool_calls": [], "answer": "No tool fits."}
    assert "THE-ANSWER-KEY" not in "\n".join(sent)
    assert "Be brief." in sent[0]


def test_a_request_without_the_right_signature_is_refused():
    import os

    script([{"content": "ok"}])
    env = {**os.environ, **EVAL_ENV, "LIGHTTRACK_HTTP_TARGET_SECRET": "s3cret-for-tests"}
    body = json.dumps({"input": "hello"})
    assert post(env, body)[0] == 401
    assert post(env, body, {"x-lighttrack-signature": "sha256=00"})[0] == 401
    good = signature("s3cret-for-tests", body.encode())
    assert post(env, body, {"x-lighttrack-signature": good})[0] == 200


def test_the_harness_will_not_listen_off_loopback_without_a_secret():
    assert refuse_host("127.0.0.1", {}) is None
    assert "LIGHTTRACK_HTTP_TARGET_SECRET" in refuse_host("0.0.0.0", {})
    assert refuse_host("0.0.0.0", {"LIGHTTRACK_HTTP_TARGET_SECRET": "x"}) is None
