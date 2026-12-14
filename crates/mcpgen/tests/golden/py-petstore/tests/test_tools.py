"""The rendered server's contract, through an in-process client: deterministic tools/list,
annotations on every tool, invalid input as `isError`, structured output that satisfies the
declared schema, and cursor paging that round-trips. No network: the upstream is stubbed."""

from __future__ import annotations

import json
import urllib.parse

import pytest
from mcp import Client

from petstore_mcp import upstream
from petstore_mcp.server import TOOLS, create_server
from petstore_mcp.validation import validator
from samples import ENV, SAMPLES

pytestmark = pytest.mark.anyio

NAMES = [t.name for t in TOOLS]
HINTS = ["read_only_hint", "destructive_hint", "idempotent_hint", "open_world_hint"]


@pytest.fixture
def anyio_backend():
    return "asyncio"


@pytest.fixture(autouse=True)
def env(monkeypatch):
    for k, v in ENV.items():
        monkeypatch.setenv(k, v)
    yield
    upstream.set_transport(None)


def stub(answer, status=200):
    """Stub the upstream: answer `answer(url)` (None = 204) and remember the URLs asked for."""
    seen = []

    def transport(req):
        url = urllib.parse.urlsplit(req.url)
        seen.append(url)
        body = answer(url)
        if body is None:
            return upstream.Response(204, "No Content", {}, "")
        reason = "OK" if status < 400 else "Internal Server Error"
        return upstream.Response(status, reason, {"content-type": "application/json"}, json.dumps(body))

    upstream.set_transport(transport)
    return seen


def query(url, key):
    values = urllib.parse.parse_qs(url.query).get(key)
    return values[-1] if values else None


async def test_tools_list_answers_in_plan_order_every_time():
    async with Client(create_server()) as client:
        first = [t.name for t in (await client.list_tools()).tools]
        second = [t.name for t in (await client.list_tools()).tools]
    assert first == NAMES
    assert second == first


async def test_every_tool_states_all_four_annotations_and_a_description():
    async with Client(create_server()) as client:
        for tool in (await client.list_tools()).tools:
            assert tool.annotations is not None, tool.name
            for hint in HINTS:
                assert isinstance(getattr(tool.annotations, hint), bool), f"{tool.name}.{hint}"
            assert tool.description, tool.name


@pytest.mark.parametrize("name", [n for n in NAMES if "invalid" in SAMPLES[n]])
async def test_invalid_input_is_an_is_error_result_not_a_protocol_error(name):
    # The upstream would answer, so only argument validation can make this call fail.
    seen = stub(lambda url: SAMPLES[name]["upstream"])
    async with Client(create_server()) as client:
        result = await client.call_tool(name, SAMPLES[name]["invalid"])
    assert result.is_error is True
    assert seen == [], "an invalid call must not reach the upstream API"


@pytest.mark.parametrize("name", NAMES)
async def test_structured_content_satisfies_the_output_schema(name):
    sample = SAMPLES[name]
    stub(lambda url: sample["upstream"])
    async with Client(create_server()) as client:
        result = await client.call_tool(name, sample["args"])
        schema = next(t for t in (await client.list_tools()).tools if t.name == name).output_schema
    assert not result.is_error, result.content
    assert list(validator(schema).iter_errors(result.structured_content)) == []


@pytest.mark.parametrize("name", NAMES)
async def test_an_upstream_failure_is_an_actionable_is_error(name):
    stub(lambda url: {"error": "boom"}, status=500)
    async with Client(create_server()) as client:
        result = await client.call_tool(name, SAMPLES[name]["args"])
    assert result.is_error is True
    assert "500" in json.dumps([c.model_dump(mode="json") for c in result.content])


@pytest.mark.parametrize("name", [n for n in NAMES if SAMPLES[n]["credentials"]])
async def test_a_missing_credential_is_named_without_echoing_any_value(name, monkeypatch):
    sample = SAMPLES[name]
    stub(lambda url: sample["upstream"])
    for k in sample["credentials"]:
        monkeypatch.delenv(k, raising=False)
    async with Client(create_server()) as client:
        result = await client.call_tool(name, sample["args"])
    assert result.is_error is True
    text = json.dumps([c.model_dump(mode="json") for c in result.content])
    assert any(k in text for k in sample["credentials"])
    for v in ENV.values():
        assert v not in text


@pytest.mark.parametrize("name", [n for n in NAMES if "paging" in SAMPLES[n]])
async def test_a_cursor_round_trips(name):
    sample = SAMPLES[name]
    paging = sample["paging"]
    page = sample["upstream"]
    seen = stub(
        lambda url: page if query(url, paging["param"]) == "page-2" else {**page, paging["next"]: "page-2"}
    )
    async with Client(create_server()) as client:
        first = await client.call_tool(name, sample["args"])
        assert first.structured_content["nextCursor"] == "page-2"
        second = await client.call_tool(name, {**sample["args"], paging["param"]: "page-2"})
    assert not second.is_error
    assert "nextCursor" not in second.structured_content
    assert query(seen[-1], paging["param"]) == "page-2"
