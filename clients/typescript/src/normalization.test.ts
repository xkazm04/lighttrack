/** The event `track()` produces: measured counts only, the original provider, the error. */

import "./test_hermetic.ts";
import { test } from "node:test";
import assert from "node:assert/strict";

import { LightTrack, wrapOpenAI } from "./index.ts";

function capture() {
  const sent: any[] = [];
  const lt = new LightTrack({ project: "p", journal: false });
  (lt as any).post = (_path: string, body: any) => {
    sent.push(body);
  };
  return { lt, sent };
}

test("unmeasured counts are omitted and marked", () => {
  const { lt, sent } = capture();
  lt.track("openai", "gpt-4o");
  assert.equal(sent[0].usage, undefined);
  assert.deepEqual(sent[0].metadata.lt_usage_unreported, ["input", "output"]);
});

test("a measured zero is sent and unmarked", () => {
  const { lt, sent } = capture();
  lt.track("openai", "gpt-4o", { inputTokens: 0, outputTokens: 0 });
  assert.deepEqual(sent[0].usage, { input: 0, output: 0 });
  assert.equal(sent[0].metadata, undefined);
});

test("partial usage names the missing field", () => {
  const { lt, sent } = capture();
  lt.track("openai", "gpt-4o", { inputTokens: 12 });
  assert.deepEqual(sent[0].usage, { input: 12 });
  assert.deepEqual(sent[0].metadata.lt_usage_unreported, ["output"]);
});

test("caller metadata survives and is not mutated", () => {
  const { lt, sent } = capture();
  const mine = { k: 1 };
  lt.track("openai", "gpt-4o", { metadata: mine });
  assert.equal(sent[0].metadata.k, 1);
  assert.deepEqual(mine, { k: 1 });
});

test("a span without usage invents no zero", () => {
  const { lt, sent } = capture();
  lt.span("openai", "gpt-4o").end();
  assert.equal(sent[0].usage, undefined);
});

test("a provider response without usage", () => {
  const { lt, sent } = capture();
  lt.trackOpenAI({ model: "gpt-4o-mini" });
  assert.equal(sent[0].usage, undefined);
  assert.deepEqual(sent[0].metadata.lt_usage_unreported, ["input", "output"]);
});

test("a collapsed provider spelling keeps the original", () => {
  const { lt, sent } = capture();
  lt.track("azure", "gpt-4o", { inputTokens: 1, outputTokens: 1 });
  assert.equal(sent[0].provider, "openai");
  assert.equal(sent[0].metadata.lt_provider, "azure");
  lt.track("google-genai", "g", { inputTokens: 1, outputTokens: 1 });
  assert.equal(sent[1].provider, "google");
});

test("a wrapped call that throws records class and status", async () => {
  const { lt, sent } = capture();
  class RateLimitError extends Error {
    status = 429;
  }
  const client: any = {
    chat: { completions: { create: async () => { throw new RateLimitError("slow down"); } } },
  };
  wrapOpenAI(client, lt);
  await assert.rejects(client.chat.completions.create({ model: "gpt-4o" }));
  assert.match(sent[0].error, /slow down/);
  assert.equal(sent[0].metadata.lt_error_type, "RateLimitError");
  assert.equal(sent[0].metadata.lt_error_status, 429);
  assert.equal(sent[0].usage, undefined);
});

test("usageUnknown marks the event", () => {
  const { lt, sent } = capture();
  lt.track("openai", "gpt-4o", { usageUnknown: true, inputTokens: 5 });
  assert.equal(sent[0].usage, undefined);
  assert.deepEqual(sent[0].metadata.lt_usage_unreported, ["input", "output"]);
});
