"""The HTTP entry: Protected Resource Metadata (RFC 9728), the bearer gate (audience, issuer, expiry,
algorithm, scopes), the DNS-rebinding guard, real Streamable HTTP through the SDK client, and the
MF-SEC-02 refusals. No network: tokens are signed here, the key is local, the upstream is stubbed."""

from __future__ import annotations

import json
import time
from types import SimpleNamespace

import httpx2
import jwt
import pytest
from cryptography.hazmat.primitives.asymmetric import ec
from mcp import Client
from mcp.client.streamable_http import streamable_http_client

from petstore_mcp import upstream
from petstore_mcp.http.app import http_app
from petstore_mcp.http.auth import JwtVerifier, scopes
from petstore_mcp.http.config import http_config, mutating_tools
from petstore_mcp.server import TOOLS
from samples import ENV, SAMPLES

pytestmark = pytest.mark.anyio

ISSUER = "https://auth.example.test"
SCOPE = "mcp:tools"
OAUTH = {"MCP_AUTH_ISSUER": ISSUER, "MCP_AUTH_JWKS_URL": f"{ISSUER}/jwks", "MCP_AUTH_SCOPES": SCOPE}
KEY = ec.generate_private_key(ec.SECP256R1())
CFG = http_config(OAUTH, TOOLS)
METADATA = CFG.resource.replace("/mcp", "/.well-known/oauth-protected-resource/mcp", 1)


@pytest.fixture
def anyio_backend():
    return "asyncio"


@pytest.fixture(autouse=True)
def env(monkeypatch):
    for k, v in ENV.items():
        monkeypatch.setenv(k, v)
    yield
    upstream.set_transport(None)


@pytest.fixture
async def app():
    guard = http_app(CFG, JwtVerifier(ISSUER, CFG.resource, lambda _token: KEY.public_key()))
    async with guard.app.router.lifespan_context(guard.app):
        yield guard


def token(*, iss=ISSUER, aud=None, scope=SCOPE, exp=300, key=None, alg="ES256"):
    claims = {"iss": iss, "aud": aud or CFG.resource, "sub": "user-1", "client_id": "test-client", "scope": scope}
    claims["exp"] = int(time.time()) + exp
    return jwt.encode(claims, key or KEY, algorithm=alg, headers={"kid": "test"})


def http(app, **headers):
    return httpx2.AsyncClient(transport=httpx2.ASGITransport(app=app), base_url=CFG.resource, headers=headers)


async def post(app, **headers):
    async with http(app, **headers) as h:
        body = {"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}
        return await h.post(CFG.resource, json=body, headers={"accept": "application/json, text/event-stream"})


async def test_metadata_is_served_at_the_path_inserted_well_known_uri(app):
    async with http(app) as h:
        res = await h.get(METADATA)
    assert res.status_code == 200
    doc = res.json()
    assert doc["resource"].rstrip("/") == CFG.resource
    assert [a.rstrip("/") for a in doc["authorization_servers"]] == [ISSUER]
    assert doc["scopes_supported"] == [SCOPE]
    assert doc["bearer_methods_supported"] == ["header"]


async def test_no_token_is_401_pointing_at_the_metadata(app):
    res = await post(app)
    assert res.status_code == 401
    challenge = res.headers["www-authenticate"]
    assert 'error="invalid_token"' in challenge
    assert f'resource_metadata="{METADATA}"' in challenge


@pytest.mark.parametrize(
    "claims",
    [{"aud": "https://other.example.test/mcp"}, {"iss": "https://evil.example.test"}, {"exp": -120}],
    ids=["another audience", "another issuer", "expired"],
)
async def test_a_token_not_for_this_server_is_401(app, claims):
    assert (await post(app, authorization=f"Bearer {token(**claims)}")).status_code == 401


async def test_hmac_signed_and_malformed_tokens_are_401(app):
    hmac = token(key="a-shared-secret-the-server-never-holds", alg="HS256")
    assert (await post(app, authorization=f"Bearer {hmac}")).status_code == 401
    assert (await post(app, authorization="Bearer not-a-jwt")).status_code == 401


async def test_a_token_without_the_scope_is_403_insufficient_scope(app):
    res = await post(app, authorization=f"Bearer {token(scope='something:else')}")
    assert res.status_code == 403
    assert 'error="insufficient_scope"' in res.headers["www-authenticate"]


async def test_a_foreign_origin_or_host_is_403_before_the_token_is_read(app):
    good = f"Bearer {token()}"
    assert (await post(app, authorization=good, origin="https://evil.example.test")).status_code == 403
    assert (await post(app, authorization=good, host="evil.example.test")).status_code == 403
    assert (await post(app, origin="https://evil.example.test")).status_code == 403


def test_scopes_come_from_scope_or_scp():
    assert scopes({"scope": "a b"}) == ["a", "b"]
    assert scopes({"scp": ["a", "b"]}) == ["a", "b"]
    assert scopes({}) == []


async def test_a_valid_token_lists_and_calls_over_http_and_never_reaches_the_upstream(app):
    bearer = token()
    tool = next((t for t in TOOLS if t.annotations and t.annotations.read_only_hint is True), TOOLS[0])
    sample = SAMPLES[tool.name]
    seen = []

    def transport(req):
        seen.append(req)
        if sample["upstream"] is None:
            return upstream.Response(204, "No Content", {}, "")
        return upstream.Response(200, "OK", {"content-type": "application/json"}, json.dumps(sample["upstream"]))

    upstream.set_transport(transport)
    async with http(app, authorization=f"Bearer {bearer}") as h:
        async with Client(streamable_http_client(CFG.resource, http_client=h)) as client:
            listed = await client.list_tools()
            assert [t.name for t in listed.tools] == [t.name for t in TOOLS]
            result = await client.call_tool(tool.name, sample["args"])
    assert not result.is_error, result.content
    assert seen, "the call reached the upstream"
    for req in seen:
        assert all(bearer not in v for v in req.headers.values()), "the client's token was passed through"


READ_ONLY = [SimpleNamespace(name="x_get", annotations=SimpleNamespace(read_only_hint=True))]
MUTATING = [
    SimpleNamespace(name="x_delete", annotations=SimpleNamespace(read_only_hint=False)),
    SimpleNamespace(name="x_unstated", annotations=None),
]


def test_mf_sec_02_refuses_a_tool_that_is_not_read_only_without_oauth():
    with pytest.raises(ValueError, match=r"MF-SEC-02.*x_delete, x_unstated"):
        http_config({}, MUTATING)
    assert mutating_tools(MUTATING) == ["x_delete", "x_unstated"]


@pytest.mark.skipif(not mutating_tools(TOOLS), reason="this server has only read-only tools")
def test_mf_sec_02_refuses_this_servers_own_tools_without_oauth():
    with pytest.raises(ValueError, match="MF-SEC-02"):
        http_config({}, TOOLS)


def test_a_read_only_server_runs_on_loopback_without_oauth_and_nowhere_else():
    cfg = http_config({}, READ_ONLY)
    assert (cfg.host, cfg.port, cfg.oauth) == ("127.0.0.1", 8789, None)
    with pytest.raises(ValueError, match="refusing to listen on 0.0.0.0"):
        http_config({"MCP_HTTP_HOST": "0.0.0.0"}, READ_ONLY)


def test_an_incomplete_or_insecure_oauth_configuration_is_refused():
    with pytest.raises(ValueError, match="MCP_AUTH_JWKS_URL"):
        http_config({"MCP_AUTH_ISSUER": ISSUER}, READ_ONLY)
    with pytest.raises(ValueError, match="https"):
        http_config({**OAUTH, "MCP_AUTH_ISSUER": "http://auth.example.test"}, READ_ONLY)
    with pytest.raises(ValueError, match="https"):
        http_config({**OAUTH, "MCP_RESOURCE_URL": "http://mcp.example.test/mcp"}, READ_ONLY)
    remote = http_config(
        {**OAUTH, "MCP_HTTP_HOST": "0.0.0.0", "MCP_RESOURCE_URL": "https://mcp.example.test/mcp"}, MUTATING
    )
    assert remote.hosts == ["mcp.example.test"]
    assert remote.oauth is not None and remote.oauth.scopes == [SCOPE]
