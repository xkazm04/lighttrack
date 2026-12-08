/** Admission must say what it did not check, and a refusal or a failed refresh must leave a trace. */

import "./test_hermetic.ts";
import { test } from "node:test";
import assert from "node:assert/strict";

import {
  AdmissionCache,
  LightTrack,
  LightTrackBudgetExceeded,
  parseLimitView,
  withUseCase,
  wrapOpenAI,
} from "./index.ts";

function client(cfg: Record<string, unknown> = {}) {
  return new LightTrack({ project: "p", journal: false, quiet: false, ...cfg });
}

function fakeOpenAI() {
  const seen: any[] = [];
  const c: any = {
    chat: {
      completions: {
        create: async (req: any) => {
          seen.push(req);
          return { model: "gpt-4o", usage: { prompt_tokens: 1, completion_tokens: 1 } };
        },
      },
    },
  };
  return { c, seen };
}

function capture(lt: LightTrack) {
  const sent: any[] = [];
  (lt as any).post = (_p: string, body: any) => {
    sent.push(body);
  };
  return sent;
}

test("unobserved admits but is not checked", () => {
  const v = new AdmissionCache().admit({ nowMs: 1000 });
  assert.equal(v.ok, true);
  assert.equal(v.checked, false);
});

test("observed and clean is checked", () => {
  const cache = new AdmissionCache();
  cache.observe(parseLimitView(200, {}, { usage_ratio: 0.2 }), 0);
  const v = cache.admit({ nowMs: 1000 });
  assert.equal(v.ok, true);
  assert.equal(v.checked, true);
});

test("stale admits but is not checked", () => {
  const cache = new AdmissionCache({ ttlMs: 1000 });
  cache.observe(parseLimitView(200, {}, { usage_ratio: 0.2 }), 0);
  const v = cache.admit({ nowMs: 5000 });
  assert.equal(v.stale, true);
  assert.equal(v.checked, false);
});

test("a failed limits refresh is reported", async () => {
  const lt = client();
  (lt as any).request = async () => {
    throw new Error("no route");
  };
  await lt.refreshLimits();
  assert.equal(lt.diag.emitted, 1);
});

test("an unrecorded block is reported", () => {
  const lt = client({ enforce: "block" });
  lt.limits.observe(parseLimitView(200, {}, { usage_ratio: 1.0 }));
  assert.throws(() => lt.gate("summarize"), LightTrackBudgetExceeded);
  assert.equal(lt.diag.emitted, 1);
});

test("a recorded block needs no extra warning", () => {
  const lt = client({ enforce: "block", recordBlocked: true });
  capture(lt);
  lt.limits.observe(parseLimitView(200, {}, { usage_ratio: 1.0 }));
  assert.throws(() => lt.gate("summarize"), LightTrackBudgetExceeded);
  assert.equal(lt.diag.emitted, 0);
});

test("the shed draw uses the recorded event's id", async () => {
  const lt = client({ enforce: "block" });
  lt.limits.observe(parseLimitView(200, {}, { usage_ratio: 0.1 }));
  const drawn: any[] = [];
  const real = lt.limits.admit.bind(lt.limits);
  lt.limits.admit = (q: any) => {
    drawn.push(q.eventId);
    return real(q);
  };
  const sent = capture(lt);
  const { c } = fakeOpenAI();
  wrapOpenAI(c, lt);
  await c.chat.completions.create({ model: "gpt-4o" });
  assert.equal(drawn.length, 1);
  assert.equal(sent[0].id, drawn[0]);
});

test("a blocked event keeps the drawn id", () => {
  const lt = client({ enforce: "block", recordBlocked: true });
  lt.limits.observe(parseLimitView(200, {}, { usage_ratio: 1.0 }));
  const drawn: any[] = [];
  const real = lt.limits.admit.bind(lt.limits);
  lt.limits.admit = (q: any) => {
    drawn.push(q.eventId);
    return real(q);
  };
  const sent = capture(lt);
  assert.throws(() => lt.gate("x"), LightTrackBudgetExceeded);
  assert.equal(sent[0].id, drawn[0]);
});

test("wrap-level name reaches the event", async () => {
  const lt = client();
  const sent = capture(lt);
  const { c } = fakeOpenAI();
  wrapOpenAI(c, lt, { name: "summarize" });
  await c.chat.completions.create({ model: "gpt-4o" });
  assert.equal(sent[0].name, "summarize");
});

test("per-call and ambient names override in order", async () => {
  const lt = client();
  const sent = capture(lt);
  const { c } = fakeOpenAI();
  wrapOpenAI(c, lt, { name: "base" });
  await withUseCase("ambient", async () => {
    await c.chat.completions.create({ model: "gpt-4o" });
    await c.chat.completions.create({ model: "gpt-4o", lt_name: "percall" });
  });
  assert.deepEqual(sent.map((e) => e.name), ["ambient", "percall"]);
});

test("lt_name never reaches the provider", async () => {
  const lt = client();
  capture(lt);
  const { c, seen } = fakeOpenAI();
  wrapOpenAI(c, lt);
  await c.chat.completions.create({ model: "gpt-4o", lt_name: "x" });
  assert.equal("lt_name" in seen[0], false);
});

test("the name scopes the gate", async () => {
  const lt = client({ enforce: "block" });
  lt.limits.observe(parseLimitView(200, {}, { usage_ratio: 1.0, scope: { name: "summarize" } }));
  capture(lt);
  const { c } = fakeOpenAI();
  wrapOpenAI(c, lt, { name: "summarize" });
  await assert.rejects(async () => c.chat.completions.create({ model: "gpt-4o" }), LightTrackBudgetExceeded);
});
