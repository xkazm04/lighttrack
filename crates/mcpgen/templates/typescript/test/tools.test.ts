// The rendered server's contract, through an in-memory client: deterministic tools/list,
// annotations on every tool, invalid input as `isError`, structured output that satisfies the
// declared schema, and cursor paging that round-trips. No network: the upstream is stubbed.

import { Client } from "@modelcontextprotocol/client";
import { InMemoryTransport } from "@modelcontextprotocol/server";
import { afterEach, beforeAll, describe, expect, it } from "vitest";

import { createServer, TOOLS } from "../src/server.js";
import { setFetch } from "../src/upstream.js";
import { ENV, SAMPLES } from "./samples.js";

async function connect(): Promise<Client> {
  const [clientSide, serverSide] = InMemoryTransport.createLinkedPair();
  await createServer().connect(serverSide);
  const client = new Client({ name: "rendered-server-test", version: "0.0.0" });
  await client.connect(clientSide);
  return client;
}

/** Stub the upstream: answer `body` (null = 204) and remember the URLs asked for. */
function upstream(answer: (url: URL) => unknown, status = 200): URL[] {
  const seen: URL[] = [];
  setFetch(async (input) => {
    const url = new URL(input);
    seen.push(url);
    const body = answer(url);
    if (body === null || body === undefined) return new Response(null, { status: 204 });
    return new Response(JSON.stringify(body), {
      status,
      headers: { "content-type": "application/json" },
    });
  });
  return seen;
}

beforeAll(() => {
  Object.assign(process.env, ENV);
});
afterEach(() => {
  Object.assign(process.env, ENV);
});

describe("tools/list", () => {
  it("answers in the plan's order, every time", async () => {
    const client = await connect();
    const first = (await client.listTools()).tools.map((t) => t.name);
    const second = (await client.listTools()).tools.map((t) => t.name);
    expect(first).toEqual(TOOLS.map((t) => t.name));
    expect(second).toEqual(first);
  });

  it("states all four annotations on every tool", async () => {
    const client = await connect();
    for (const tool of (await client.listTools()).tools) {
      const a = tool.annotations ?? {};
      for (const hint of ["readOnlyHint", "destructiveHint", "idempotentHint", "openWorldHint"] as const) {
        expect(typeof a[hint], `${tool.name}.${hint}`).toBe("boolean");
      }
      expect(tool.description, tool.name).toBeTruthy();
    }
  });
});

describe.each(TOOLS.map((t) => [t.name, t] as const))("%s", (name, tool) => {
  const sample = SAMPLES[name]!;

  it.runIf(sample.invalid !== undefined)("answers invalid input with isError, not a protocol error", async () => {
    // The upstream would answer, so only argument validation can make this call fail.
    const seen = upstream(() => sample.upstream);
    const client = await connect();
    const result = await client.callTool({ name, arguments: sample.invalid });
    expect(result.isError).toBe(true);
    expect(seen, "an invalid call must not reach the upstream API").toEqual([]);
  });

  it("returns structuredContent that satisfies its output schema", async () => {
    upstream(() => sample.upstream);
    const client = await connect();
    const result = await client.callTool({ name, arguments: sample.args });
    expect(result.isError ?? false, JSON.stringify(result.content)).toBe(false);
    expect(tool.outputSchema.safeParse(result.structuredContent).success).toBe(true);
  });

  it("turns an upstream failure into an actionable isError", async () => {
    upstream(() => ({ error: "boom" }), 500);
    const client = await connect();
    const result = await client.callTool({ name, arguments: sample.args });
    expect(result.isError).toBe(true);
    expect(JSON.stringify(result.content)).toContain("500");
  });

  it.runIf(sample.credentials.length > 0)("names a missing credential without echoing any value", async () => {
    upstream(() => sample.upstream);
    const names = sample.credentials;
    for (const k of names) delete process.env[k];
    const client = await connect();
    const result = await client.callTool({ name, arguments: sample.args });
    expect(result.isError).toBe(true);
    const text = JSON.stringify(result.content);
    expect(names.some((k) => text.includes(k))).toBe(true);
    for (const v of Object.values(ENV)) expect(text).not.toContain(v);
  });

  it.runIf(sample.paging !== undefined)("round-trips a cursor", async () => {
    const paging = sample.paging!;
    const page = sample.upstream as Record<string, unknown>;
    const seen = upstream((url) =>
      url.searchParams.get(paging.param) === "page-2" ? page : { ...page, [paging.next]: "page-2" },
    );
    const client = await connect();
    const first = await client.callTool({ name, arguments: sample.args });
    const next = (first.structuredContent as Record<string, unknown>).nextCursor;
    expect(next).toBe("page-2");
    const second = await client.callTool({ name, arguments: { ...sample.args, [paging.param]: next } });
    expect(second.isError ?? false).toBe(false);
    expect((second.structuredContent as Record<string, unknown>).nextCursor).toBeUndefined();
    expect(seen.at(-1)?.searchParams.get(paging.param)).toBe("page-2");
  });
});
