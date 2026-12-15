// The HTTP entry: Protected Resource Metadata (RFC 9728), the bearer gate (audience, issuer, expiry,
// algorithm, scopes), the DNS-rebinding guards, real Streamable HTTP through the SDK client, and the
// MF-SEC-02 refusals. No network: tokens are signed here, the keys are local, the upstream is stubbed.

import { Client, StreamableHTTPClientTransport } from "@modelcontextprotocol/client";
import { createLocalJWKSet, exportJWK, generateKeyPair, SignJWT } from "jose";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

import { httpApp } from "../src/http/app.js";
import { scopes, verifier } from "../src/http/auth.js";
import { httpConfig, mutatingTools, type ToolLike } from "../src/http/config.js";
import { TOOLS } from "../src/server.js";
import { setFetch } from "../src/upstream.js";
import { ENV, SAMPLES } from "./samples.js";

const ISSUER = "https://auth.example.test";
const SCOPE = "mcp:tools";
const OAUTH = { MCP_AUTH_ISSUER: ISSUER, MCP_AUTH_JWKS_URL: `${ISSUER}/jwks`, MCP_AUTH_SCOPES: SCOPE };

const { publicKey, privateKey } = await generateKeyPair("ES256");
const keys = createLocalJWKSet({ keys: [{ ...(await exportJWK(publicKey)), kid: "test", alg: "ES256" }] });
const cfg = httpConfig(OAUTH, TOOLS);
const app = httpApp(cfg, verifier(ISSUER, cfg.resource, keys));

beforeAll(() => {
  Object.assign(process.env, ENV);
});
afterAll(() => app.close());

async function token(claims: { iss?: string; aud?: string; scope?: string; exp?: number | string } = {}): Promise<string> {
  return new SignJWT({ scope: claims.scope ?? SCOPE, client_id: "test-client" })
    .setProtectedHeader({ alg: "ES256", kid: "test" })
    .setIssuer(claims.iss ?? ISSUER)
    .setAudience(claims.aud ?? cfg.resource.href)
    .setSubject("user-1")
    .setIssuedAt()
    .setExpirationTime(claims.exp ?? "5m")
    .sign(privateKey);
}

/** A request as the Node adapter builds one: `Host` is the URL's host unless the test says otherwise. */
function request(url: string | URL, init: RequestInit = {}): Request {
  const req = new Request(url, init);
  if (!req.headers.has("host")) req.headers.set("host", new URL(req.url).host);
  return req;
}

function post(headers: Record<string, string> = {}): Promise<Response> {
  return app.fetch(
    request(cfg.resource, {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json, text/event-stream", ...headers },
      body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list", params: {} }),
    }),
  );
}

describe("protected resource metadata", () => {
  it("is served at the path-inserted well-known URI and names the issuer", async () => {
    expect(app.metadataUrl).toBe(`${cfg.resource.origin}/.well-known/oauth-protected-resource/mcp`);
    const res = await app.fetch(request(app.metadataUrl));
    expect(res.status).toBe(200);
    expect(await res.json()).toMatchObject({
      resource: cfg.resourceId,
      authorization_servers: [ISSUER],
      scopes_supported: [SCOPE],
      bearer_methods_supported: ["header"],
    });
  });
});

describe("the bearer gate", () => {
  it("answers a request without a token 401, pointing at the metadata", async () => {
    const res = await post();
    expect(res.status).toBe(401);
    const challenge = res.headers.get("www-authenticate") ?? "";
    expect(challenge).toContain('error="invalid_token"');
    expect(challenge).toContain(`resource_metadata="${app.metadataUrl}"`);
  });

  it.each([
    ["issued for another server (audience)", { aud: "https://other.example.test/mcp" }],
    ["from another issuer", { iss: "https://evil.example.test" }],
    ["expired", { exp: Math.floor(Date.now() / 1000) - 120 }],
  ])("refuses a token %s with 401", async (_why, claims) => {
    expect((await post({ authorization: `Bearer ${await token(claims)}` })).status).toBe(401);
  });

  it("refuses an HMAC-signed token and a malformed one with 401", async () => {
    const hmac = await new SignJWT({ scope: SCOPE })
      .setProtectedHeader({ alg: "HS256", kid: "test" })
      .setIssuer(ISSUER)
      .setAudience(cfg.resource.href)
      .setExpirationTime("5m")
      .sign(new TextEncoder().encode("a-shared-secret-the-server-never-holds"));
    expect((await post({ authorization: `Bearer ${hmac}` })).status).toBe(401);
    expect((await post({ authorization: "Bearer not-a-jwt" })).status).toBe(401);
  });

  it("answers a token without the required scope 403 insufficient_scope", async () => {
    const res = await post({ authorization: `Bearer ${await token({ scope: "something:else" })}` });
    expect(res.status).toBe(403);
    expect(res.headers.get("www-authenticate") ?? "").toContain('error="insufficient_scope"');
  });

  it("refuses a foreign Origin or Host with 403 before reading the token", async () => {
    const bearer = `Bearer ${await token()}`;
    expect((await post({ authorization: bearer, origin: "https://evil.example.test" })).status).toBe(403);
    expect((await post({ authorization: bearer, host: "evil.example.test" })).status).toBe(403);
  });

  it("reads scopes from `scope` or `scp`", () => {
    expect(scopes({ scope: "a b" })).toEqual(["a", "b"]);
    expect(scopes({ scp: ["a", "b"] })).toEqual(["a", "b"]);
    expect(scopes({})).toEqual([]);
  });
});

describe("over Streamable HTTP with a valid token", () => {
  const tool = TOOLS.find((t) => t.annotations.readOnlyHint === true) ?? TOOLS[0];

  it("lists the tools in plan order and calls one; the upstream never sees the client's token", async () => {
    const bearer = await token();
    const sample = SAMPLES[tool.name]!;
    const upstream: Headers[] = [];
    setFetch(async (_input, init) => {
      upstream.push(new Headers(init.headers));
      if (sample.upstream === null || sample.upstream === undefined) return new Response(null, { status: 204 });
      return Response.json(sample.upstream);
    });
    const client = new Client({ name: "http-test", version: "0.0.0" });
    await client.connect(
      new StreamableHTTPClientTransport(cfg.resource, {
        fetch: (url, init) => app.fetch(request(url, init)),
        requestInit: { headers: { authorization: `Bearer ${bearer}` } },
      }),
    );
    expect((await client.listTools()).tools.map((t) => t.name)).toEqual(TOOLS.map((t) => t.name));
    const result = await client.callTool({ name: tool.name, arguments: sample.args });
    expect(result.isError, JSON.stringify(result.content)).toBeFalsy();
    expect(upstream.length).toBeGreaterThan(0);
    for (const headers of upstream) {
      for (const [, value] of headers) expect(value).not.toContain(bearer);
    }
    await client.close();
  });
});

describe("MF-SEC-02 and the bind address", () => {
  const readOnly: ToolLike[] = [{ name: "x_get", annotations: { readOnlyHint: true } }];
  const mutating: ToolLike[] = [{ name: "x_delete", annotations: { readOnlyHint: false } }, { name: "x_unstated", annotations: {} }];

  it("refuses to serve a tool that is not read-only without OAuth, naming the rule", () => {
    expect(() => httpConfig({}, mutating)).toThrow(/MF-SEC-02.*x_delete, x_unstated/);
    expect(mutatingTools(mutating)).toEqual(["x_delete", "x_unstated"]);
  });

  it.runIf(mutatingTools(TOOLS).length > 0)("refuses this server's own tools without OAuth", () => {
    expect(() => httpConfig({}, TOOLS)).toThrow(/MF-SEC-02/);
  });

  it("serves a read-only server on loopback without OAuth, and refuses it anywhere else", () => {
    expect(httpConfig({}, readOnly)).toMatchObject({ host: "127.0.0.1", port: 8789, oauth: undefined });
    expect(() => httpConfig({ MCP_HTTP_HOST: "0.0.0.0" }, readOnly)).toThrow(/refusing to listen on 0.0.0.0/);
  });

  it("refuses an incomplete or insecure OAuth configuration", () => {
    expect(() => httpConfig({ MCP_AUTH_ISSUER: ISSUER }, readOnly)).toThrow(/MCP_AUTH_JWKS_URL/);
    expect(() => httpConfig({ ...OAUTH, MCP_AUTH_ISSUER: "http://auth.example.test" }, readOnly)).toThrow(/https/);
    expect(() => httpConfig({ ...OAUTH, MCP_RESOURCE_URL: "http://mcp.example.test/mcp" }, readOnly)).toThrow(/https/);
    const remote = httpConfig({ ...OAUTH, MCP_HTTP_HOST: "0.0.0.0", MCP_RESOURCE_URL: "https://mcp.example.test/mcp" }, mutating);
    expect(remote.hosts).toEqual(["mcp.example.test"]);
    expect(remote.oauth?.scopes).toEqual([SCOPE]);
  });
});
