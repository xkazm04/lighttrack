/**
 * Payload-shape tests for auto-instrument trace/span linkage. Network-free: a LightTrack whose
 * `post` is stubbed captures every emitted event, so we assert the `trace_id` / `span_id` /
 * `parent_span_id` shape end-to-end through `wrapOpenAI`. The span tree is only real if the first
 * call in a span *owns* its id and later calls hang under it.
 *
 * Run from `clients/typescript`:  `npx tsx --test src/instrument.test.ts`
 */

import "./test_hermetic.ts";
import { test } from "node:test";
import assert from "node:assert/strict";

import {
  LightTrack,
  wrapOpenAI,
  withTrace,
  withSpan,
  currentSpanId,
  currentTraceId,
  contextMode,
} from "./index.ts";

/** A wrapped fake OpenAI client whose emitted events are captured (no network). */
function harness() {
  const calls: any[] = [];
  const lt = new LightTrack();
  (lt as any).post = (_path: string, body: any) => {
    calls.push(body);
  };
  const client: any = {
    chat: {
      completions: {
        create: async () => ({ model: "gpt-4o", usage: { prompt_tokens: 1, completion_tokens: 1 } }),
      },
    },
  };
  wrapOpenAI(client, lt);
  const call = () => client.chat.completions.create({ model: "gpt-4o" });
  return { calls, call };
}

test("call without a span is a standalone root", async () => {
  const { calls, call } = harness();
  await call();
  assert.ok(calls[0].span_id);
  assert.equal(calls[0].parent_span_id, undefined);
  assert.ok(calls[0].trace_id);
});

test("first call owns the span; later calls nest under it", async () => {
  const { calls, call } = harness();
  await withSpan(
    async () => {
      await call();
      await call();
      await call();
    },
    { spanId: "S1" },
  );
  assert.equal(calls[0].span_id, "S1");
  assert.equal(calls[0].parent_span_id, undefined);
  assert.notEqual(calls[1].span_id, "S1");
  assert.equal(calls[1].parent_span_id, "S1");
  assert.equal(calls[2].parent_span_id, "S1");
  assert.equal(new Set(calls.map((c) => c.trace_id)).size, 1);
});

test("nested spans chain to their enclosing span", async () => {
  const { calls, call } = harness();
  await withTrace(
    async () => {
      await withSpan(
        async () => {
          await call(); // owns S1
          await withSpan(
            async () => {
              await call(); // owns S2, parent S1
              await call(); // child of S2
            },
            { spanId: "S2" },
          );
          await call(); // child of S1
        },
        { spanId: "S1" },
      );
    },
    { traceId: "T" },
  );
  const [s1o, s2o, s2c, s1c] = calls;
  assert.equal(s1o.span_id, "S1");
  assert.equal(s1o.parent_span_id, undefined);
  assert.equal(s2o.span_id, "S2");
  assert.equal(s2o.parent_span_id, "S1"); // inner span chains to the outer
  assert.equal(s2c.parent_span_id, "S2");
  assert.equal(s1c.parent_span_id, "S1");
  assert.ok(calls.every((c) => c.trace_id === "T"));
});

test("context is restored after the blocks exit", async () => {
  await withTrace(
    async () => {
      await withSpan(
        async () => {
          assert.equal(currentSpanId(), "S1");
        },
        { spanId: "S1" },
      );
      assert.equal(currentSpanId(), undefined);
      assert.equal(currentTraceId(), "T");
    },
    { traceId: "T" },
  );
  assert.equal(currentTraceId(), undefined);
});

const tick = (ms: number) => new Promise((r) => setTimeout(r, ms));

test("concurrent withTrace flows keep their own trace and span parenting", async () => {
  assert.equal(contextMode(), "async-local", "Node isolates concurrent flows automatically");
  const { calls, call } = harness();
  // Three flows interleave at every await. With a process-global context the later flows would
  // overwrite the earlier ones' ids mid-flight.
  const flow = (n: number, delay: number) =>
    withTrace(
      () =>
        withSpan(
          async () => {
            await tick(delay);
            await call(); // owns span S<n>
            await tick(delay);
            await call(); // child of S<n>
            assert.equal(currentTraceId(), `T${n}`);
            assert.equal(currentSpanId(), `S${n}`);
          },
          { spanId: `S${n}` },
        ),
      { traceId: `T${n}` },
    );
  await Promise.all([flow(1, 15), flow(2, 5), flow(3, 10)]);
  assert.equal(calls.length, 6);
  for (const n of [1, 2, 3]) {
    const mine = calls.filter((c) => c.trace_id === `T${n}`);
    assert.equal(mine.length, 2, `trace T${n} keeps both its calls`);
    const owner = mine.find((c) => c.span_id === `S${n}`);
    const child = mine.find((c) => c.span_id !== `S${n}`);
    assert.ok(owner && child);
    assert.equal(owner!.parent_span_id, undefined);
    assert.equal(child!.parent_span_id, `S${n}`);
  }
  assert.equal(currentTraceId(), undefined, "nothing leaks into the caller");
});

test("a call's span ids are fixed when it starts, not when it finishes", async () => {
  const calls: any[] = [];
  const lt = new LightTrack();
  (lt as any).post = (_p: string, body: any) => calls.push(body);
  let release!: () => void;
  const gate = new Promise<void>((r) => (release = r));
  const client: any = { chat: { completions: { create: async () => (await gate, { model: "m", usage: {} }) } } };
  wrapOpenAI(client, lt);
  const pending = withSpan(
    async () => {
      const p = client.chat.completions.create({ model: "m" }); // starts inside S1
      return p;
    },
    { spanId: "S1" },
  );
  await tick(5);
  release();
  await pending;
  assert.equal(calls[0].span_id, "S1", "identity was claimed at the start, inside the span");
});
