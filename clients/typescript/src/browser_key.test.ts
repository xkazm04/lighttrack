/** A key in a browser context warns once, can be silenced, and never fires on the server. */

import "./test_hermetic.ts";
import { test, beforeEach } from "node:test";
import assert from "node:assert/strict";

import { BROWSER_KEY_MESSAGE, isBrowserContext, warnIfBrowserKey } from "./index.ts";
import { resetBrowserKeyWarning } from "./browser_key.ts";

const page = { window: {}, document: {} };

beforeEach(() => resetBrowserKeyWarning());

test("node is not a browser context", () => {
  assert.equal(isBrowserContext(globalThis), false);
  assert.equal(isBrowserContext({}), false);
});

test("a page and a worker are browser contexts", () => {
  assert.equal(isBrowserContext(page), true);
  class WorkerGlobalScope {}
  const self = new WorkerGlobalScope();
  assert.equal(isBrowserContext({ WorkerGlobalScope, self }), true);
});

test("a key in a browser warns exactly once", () => {
  const lines: string[] = [];
  assert.equal(warnIfBrowserKey("lt_key", undefined, page, (m) => lines.push(m)), true);
  assert.equal(warnIfBrowserKey("lt_key", undefined, page, (m) => lines.push(m)), false);
  assert.deepEqual(lines, [BROWSER_KEY_MESSAGE]);
  assert.match(lines[0]!, /scopes/);
  assert.match(lines[0]!, /public/);
});

test("browserKeyWarning: false suppresses it", () => {
  const lines: string[] = [];
  assert.equal(warnIfBrowserKey("lt_key", false, page, (m) => lines.push(m)), false);
  assert.equal(lines.length, 0);
});

test("no key, or a server context, never warns", () => {
  const lines: string[] = [];
  assert.equal(warnIfBrowserKey(undefined, undefined, page, (m) => lines.push(m)), false);
  assert.equal(warnIfBrowserKey("lt_key", undefined, {}, (m) => lines.push(m)), false);
  assert.equal(lines.length, 0);
});

test("a throwing console cannot break construction", () => {
  assert.doesNotThrow(() =>
    warnIfBrowserKey("lt_key", undefined, page, () => {
      throw new Error("console gone");
    }),
  );
});
