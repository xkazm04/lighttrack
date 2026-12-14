/** `LightTrack.outcome()`: one POST to /v1/outcomes, never a throw, and never the app's `source`. */
import "./test_hermetic.ts";
import { test } from "node:test";
import assert from "node:assert/strict";

import { LightTrack } from "./index.ts";

function client(cfg: ConstructorParameters<typeof LightTrack>[0] = {}) {
  const sent: { path: string; body: any }[] = [];
  const lt = new LightTrack(cfg);
  (lt as any).post = (path: string, body: any) => sent.push({ path, body });
  return { lt, sent };
}

test("outcome() posts one fact and returns its id", () => {
  const { lt, sent } = client({ project: "p", source: "checkout-service" });
  const id = lt.outcome("thumb", {
    eventId: "e-1",
    value: 0,
    actor: "user-7",
    observedAt: new Date("2026-12-01T10:00:00Z"),
  });
  assert.equal(sent.length, 1);
  assert.equal(sent[0].path, "/v1/outcomes");
  assert.match(id ?? "", /^[0-9a-f]{32}$/);
  assert.deepEqual(sent[0].body, {
    id,
    subject: "event:e-1",
    signal: "thumb",
    project_id: "p",
    value: 0,
    actor: "user-7",
    observed_at: "2026-12-01T10:00:00.000Z",
  });
});

test("a malformed outcome is reported, not thrown, and sends nothing", () => {
  const { lt, sent } = client();
  const warned: [string, string][] = [];
  (lt.diag as any).warn = (kind: string, message: string) => warned.push([kind, message]);
  assert.equal(lt.outcome("merged"), undefined);
  assert.equal(lt.outcome("merged", { eventId: "e", traceId: "t" }), undefined);
  assert.equal(sent.length, 0);
  assert.deepEqual(warned.map(([k]) => k), ["outcome-invalid", "outcome-invalid"]);
  assert.ok(warned[0][1].includes("subject_required"));
  assert.ok(warned.every(([, m]) => /^[\x20-\x7e]*$/.test(m)), "messages must be ASCII");
});

test("a disabled client sends nothing", () => {
  const { lt, sent } = client({ enabled: false });
  assert.equal(lt.outcome("merged", { eventId: "e-1" }), undefined);
  assert.equal(sent.length, 0);
});
