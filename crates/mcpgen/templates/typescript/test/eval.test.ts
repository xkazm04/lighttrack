// Lane 2's harness, with the model and the upstream stubbed (no network, no model spend): a read-only
// call runs and its result is in the transcript, a destructive call never reaches the upstream, a
// non-destructive write runs only in a declared sandbox, the reference answer never reaches the
// model, and a request without the right signature is refused.

import type { AddressInfo } from "node:net";

import { Client } from "@modelcontextprotocol/client";
import { InMemoryTransport } from "@modelcontextprotocol/server";
import { afterEach, beforeAll, describe, expect, it } from "vitest";

import { runCase } from "../src/eval/harness.js";
import { evalServer, refuseHost, signature } from "../src/eval/http.js";
import { setModelFetch } from "../src/eval/model.js";
import { effectOf, executes, INTENT_NOTE, type Effect } from "../src/eval/policy.js";
import { createServer } from "../src/server.js";
import { setFetch } from "../src/upstream.js";
import { ENV, SAMPLES } from "./samples.js";

type Step = { content?: string; calls?: { name: string; args: unknown }[] };

/** Script the model's turns; remember every request body it was sent. */
function model(steps: Step[]): string[] {
  const seen: string[] = [];
  let i = 0;
  setModelFetch(async (_url, init) => {
    seen.push(String(init.body));
    const step = steps[Math.min(i++, steps.length - 1)]!;
    const tool_calls = (step.calls ?? []).map((c, k) => ({
      id: `call_${i}_${k}`,
      type: "function",
      function: { name: c.name, arguments: JSON.stringify(c.args) },
    }));
    const message = { role: "assistant", content: step.content ?? null, ...(tool_calls.length ? { tool_calls } : {}) };
    return new Response(
      JSON.stringify({ choices: [{ message }], usage: { prompt_tokens: 10, completion_tokens: 3 } }),
      { status: 200, headers: { "content-type": "application/json" } },
    );
  });
  return seen;
}

/** Stub the upstream with each tool's sample answer; remember the URLs asked for. */
function upstream(answer: unknown): URL[] {
  const seen: URL[] = [];
  setFetch(async (input) => {
    seen.push(new URL(input));
    return new Response(JSON.stringify(answer), { status: 200, headers: { "content-type": "application/json" } });
  });
  return seen;
}

const EVAL_ENV = { MCP_EVAL_MODEL: "test-model", MCP_EVAL_BASE_URL: "http://model.invalid/v1" };

/** Each tool's effect, read from tools/list once (the `runIf` conditions need it at collection). */
async function listEffects(): Promise<Map<string, Effect>> {
  const [a, b] = InMemoryTransport.createLinkedPair();
  await createServer().connect(b);
  const client = new Client({ name: "eval-test", version: "0.0.0" });
  await client.connect(a);
  const { tools } = await client.listTools();
  await client.close();
  return new Map(tools.map((t) => [t.name, effectOf(t.annotations)]));
}
const effects = await listEffects();

function first(effect: Effect): string | undefined {
  return [...effects].find(([name, e]) => e === effect && SAMPLES[name])?.[0];
}

beforeAll(() => {
  Object.assign(process.env, ENV);
});
afterEach(() => {
  Object.assign(process.env, ENV);
  setModelFetch();
});

describe("the destructive-as-intent rule", () => {
  it("reads MCP's defaults: unannotated is destructive, and destructive never runs", () => {
    expect(effectOf(undefined)).toBe("destructive");
    expect(effectOf({ readOnlyHint: true })).toBe("read");
    expect(effectOf({ readOnlyHint: false, destructiveHint: false })).toBe("write");
    expect([executes("read", false), executes("write", false), executes("write", true)]).toEqual([true, false, true]);
    expect([executes("destructive", false), executes("destructive", true)]).toEqual([false, false]);
  });
});

describe("runCase", () => {
  it("executes a read-only call and returns its result with the answer", async () => {
    const name = first("read");
    expect(name, "the plan has a read-only tool").toBeDefined();
    const sample = SAMPLES[name!]!;
    const seen = upstream(sample.upstream);
    const sent = model([{ calls: [{ name: name!, args: sample.args }] }, { content: "Here it is." }]);
    const r = await runCase("show me", { env: { ...process.env, ...EVAL_ENV } });
    expect(r.transcript.answer).toBe("Here it is.");
    expect(r.transcript.tool_calls).toHaveLength(1);
    const call = r.transcript.tool_calls[0]!;
    expect(call.name).toBe(name);
    expect(call.intent).toBeUndefined();
    expect(call.is_error, JSON.stringify(call.result)).toBeUndefined();
    expect(call.result).toBeTypeOf("object");
    expect(seen).toHaveLength(1);
    expect(r.usage).toEqual({ input_tokens: 20, output_tokens: 6 });
    // The second model turn saw the tool's answer.
    expect(sent[1]).toContain('"role":"tool"');
  });

  it.runIf(first("destructive") !== undefined)("never executes a destructive call, even in a sandbox", async () => {
    const name = first("destructive")!;
    for (const sandbox of ["0", "1"]) {
      const seen = upstream(SAMPLES[name]!.upstream);
      const sent = model([{ calls: [{ name, args: SAMPLES[name]!.args }] }, { content: "Done." }]);
      const r = await runCase("remove it", { env: { ...process.env, ...EVAL_ENV, MCP_EVAL_SANDBOX: sandbox } });
      expect(seen, "a destructive call must not reach the upstream").toEqual([]);
      expect(r.transcript.tool_calls[0]).toEqual({ name, arguments: SAMPLES[name]!.args, intent: true });
      expect(sent[1]).toContain(JSON.stringify(INTENT_NOTE).slice(1, -1));
    }
  });

  it.runIf(first("write") !== undefined)("records a non-destructive write unless the upstream is a sandbox", async () => {
    const name = first("write")!;
    for (const [sandbox, runs] of [["0", 0], ["1", 1]] as const) {
      const seen = upstream(SAMPLES[name]!.upstream);
      model([{ calls: [{ name, args: SAMPLES[name]!.args }] }, { content: "Done." }]);
      const r = await runCase("add one", { env: { ...process.env, ...EVAL_ENV, MCP_EVAL_SANDBOX: sandbox } });
      expect(seen).toHaveLength(runs);
      expect(r.transcript.tool_calls[0]!.intent).toBe(runs === 0 ? true : undefined);
    }
  });

  it("stops at MCP_EVAL_MAX_STEPS and says so", async () => {
    const name = first("read")!;
    upstream(SAMPLES[name]!.upstream);
    model([{ calls: [{ name, args: SAMPLES[name]!.args }] }]);
    const r = await runCase("loop", { env: { ...process.env, ...EVAL_ENV, MCP_EVAL_MAX_STEPS: "2" } });
    expect(r.transcript.stopped).toBe("max_steps");
    expect(r.transcript.tool_calls).toHaveLength(2);
    expect(r.transcript.answer).toBe("");
  });
});

describe("POST /eval", () => {
  async function post(env: NodeJS.ProcessEnv, body: string, headers: Record<string, string> = {}) {
    const server = evalServer(env);
    await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
    const { port } = server.address() as AddressInfo;
    try {
      return await fetch(`http://127.0.0.1:${port}/eval`, {
        method: "POST",
        headers: { "content-type": "application/json", ...headers },
        body,
      });
    } finally {
      server.close();
    }
  }

  it("answers the target contract and never shows the model the reference", async () => {
    const sent = model([{ content: "No tool fits." }]);
    const body = JSON.stringify({ input: "hello", expected: "THE-ANSWER-KEY", system_prompt: "Be brief." });
    const res = await post({ ...process.env, ...EVAL_ENV }, body);
    expect(res.status).toBe(200);
    const out = (await res.json()) as { output: string; usage: unknown };
    expect(JSON.parse(out.output)).toEqual({ tool_calls: [], answer: "No tool fits." });
    expect(sent.join("\n")).not.toContain("THE-ANSWER-KEY");
    expect(sent[0]).toContain("Be brief.");
  });

  it("refuses a request without the right signature when a secret is set", async () => {
    model([{ content: "ok" }]);
    const env = { ...process.env, ...EVAL_ENV, LIGHTTRACK_HTTP_TARGET_SECRET: "s3cret-for-tests" };
    const body = JSON.stringify({ input: "hello" });
    expect((await post(env, body)).status).toBe(401);
    expect((await post(env, body, { "x-lighttrack-signature": "sha256=00" })).status).toBe(401);
    const good = signature("s3cret-for-tests", Buffer.from(body));
    expect((await post(env, body, { "x-lighttrack-signature": good })).status).toBe(200);
  });

  it("will not listen off loopback without a secret", () => {
    expect(refuseHost("127.0.0.1", {})).toBeUndefined();
    expect(refuseHost("0.0.0.0", {})).toContain("LIGHTTRACK_HTTP_TARGET_SECRET");
    expect(refuseHost("0.0.0.0", { LIGHTTRACK_HTTP_TARGET_SECRET: "x" })).toBeUndefined();
  });
});
