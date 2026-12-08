/** Every tracked event carries a client-minted id: it is the server's idempotence key. */
import "./test_hermetic.ts";
import { test } from "node:test";
import assert from "node:assert/strict";

import { LightTrack } from "./index.ts";

test("track() sends a distinct client-generated id on every event", () => {
  const bodies: any[] = [];
  const lt = new LightTrack();
  (lt as any).post = (_p: string, body: any) => bodies.push(body);
  lt.track("openai", "gpt-4o", { inputTokens: 1 });
  lt.track("openai", "gpt-4o", { inputTokens: 1 });
  assert.equal(bodies.length, 2);
  for (const b of bodies) assert.match(b.id, /^[0-9a-f]{32}$/);
  assert.notEqual(bodies[0].id, bodies[1].id);
});
