/**
 * One-line auto-instrumentation for the official OpenAI / Anthropic / Gemini SDK clients.
 *
 * Wrap a client once and every call it makes is captured automatically — model, token usage,
 * latency, and full trace linkage — instead of hand-writing a `track*` per call:
 *
 *   import { wrapOpenAI } from "lighttrack-client";
 *   const openai = wrapOpenAI(new OpenAI());                 // drop-in: same client, now observed
 *   const resp = await openai.chat.completions.create({ ... });
 *
 * Trace context: calls made inside `withTrace(fn)` share one `trace_id`; `withSpan(fn)` nests their
 * `parent_span_id`, so multi-step / agentic apps feed straight into the trace view. A call with no
 * active trace becomes its own single-span trace.
 *
 * Best-effort, like the rest of the client: instrumentation never throws into your app. A failing
 * provider call is still recorded as a failed span before its error rethrows.
 */

import { LightTrack, errorOpts, extractAnthropic, extractGemini, extractOpenAI } from "./index.ts";

type Extract = (resp: any) => [string | undefined, number | undefined, number | undefined, number | undefined];

// ---- trace context ---------------------------------------------------------
//
// In Node the active context lives in an AsyncLocalStorage, so each logical flow (each request,
// each concurrent `withTrace`) sees its own trace and span however its awaits interleave: this is
// the same guarantee Python gets from contextvars.
//
// Hosts with no `node:async_hooks` (browsers, edge runtimes) have no way to follow an async flow, so
// they fall back to ONE module-global context swapped around the awaited callback and restored in
// `finally`. That is correct for sequential awaits inside one trace and WRONG for interleaved
// traces: there, pass an explicit `traceId` (and `spanId`) to `withTrace` / `withSpan` for every
// concurrent flow and do not rely on inheriting the ambient one. See `contextMode()`.

/**
 * The active logical span. Its FIRST recorded call *owns* the span (emitted with `span_id === id`,
 * parenting to the enclosing span); later calls in the same span become that call's children
 * (`parent_span_id === id`). This makes the span tree real (multi-level) without emitting synthetic
 * zero-cost events to stand in for the span itself.
 */
interface SpanFrame {
  id: string;
  parentId?: string;
  owned: boolean;
}

interface Ctx {
  traceId?: string;
  span?: SpanFrame;
  /** The use-case of calls made inside `withUseCase(...)`. */
  name?: string;
}

/** The subset of `AsyncLocalStorage` used here, so this file needs no Node typings at runtime. */
interface Als {
  getStore(): Ctx | undefined;
  run<R>(store: Ctx, fn: () => R): R;
}

function alsOf(mod: any): Als | undefined {
  return mod?.AsyncLocalStorage ? (new mod.AsyncLocalStorage() as Als) : undefined;
}

/** Node >= 22.3 / 20.16 exposes the module synchronously and without an `import` a bundler would
 * try to resolve. Anywhere else this returns undefined. */
function loadAlsSync(): Als | undefined {
  try {
    const p = (globalThis as any).process;
    if (!p?.versions?.node || typeof p.getBuiltinModule !== "function") return undefined;
    return alsOf(p.getBuiltinModule("node:async_hooks"));
  } catch {
    return undefined;
  }
}

// No top-level `await`: it would make this module async, which `require()` of ESM refuses on Node
// 22+ (ERR_REQUIRE_ASYNC_MODULE) and some bundlers reject. Older Node loads the module in the
// background; calls made before it resolves use the global fallback, like a browser does.
let als: Als | undefined = loadAlsSync();
const alsReady: Promise<void> = (async () => {
  if (als) return;
  try {
    const p = (globalThis as any).process;
    if (!p?.versions?.node) return;
    als = alsOf(await import(/* @vite-ignore */ "node:async_hooks"));
  } catch {
    /* no async_hooks on this host: stay on the global fallback */
  }
})();

/** Resolves once the async-context carrier is settled (immediately on current Node). Await it
 * before starting concurrent traces on Node versions without `process.getBuiltinModule`. */
export function contextReady(): Promise<void> {
  return alsReady;
}

/** The shared context used only when there is no AsyncLocalStorage (see the note above). */
let fallbackCtx: Ctx = {};

/** `"async-local"` where concurrent flows are isolated automatically; `"global"` where callers must
 * pass explicit ids for interleaved traces. */
export function contextMode(): "async-local" | "global" {
  return als ? "async-local" : "global";
}

function active(): Ctx {
  return als ? (als.getStore() ?? {}) : fallbackCtx;
}

/** Run `fn` with `next` as the active context, restoring the previous one afterwards. */
async function runWith<T>(next: Ctx, fn: () => T | Promise<T>): Promise<T> {
  if (als) return await als.run(next, fn);
  const prev = fallbackCtx;
  fallbackCtx = next;
  try {
    return await fn();
  } finally {
    fallbackCtx = prev;
  }
}

/** A random hex id (uses `crypto.randomUUID` when available; falls back to `Math.random`). */
export function randomId(): string {
  const g = globalThis as any;
  if (g.crypto?.randomUUID) return g.crypto.randomUUID().replace(/-/g, "");
  let s = "";
  for (let i = 0; i < 32; i++) s += ((Math.random() * 16) | 0).toString(16);
  return s;
}

/** The trace id wrapped calls will use right now (undefined if no trace is open). */
export function currentTraceId(): string | undefined {
  return active().traceId;
}

/** The id of the active logical span (undefined at trace root). Calls inside it either own it (the
 * first) or nest under it (subsequent). */
export function currentSpanId(): string | undefined {
  return active().span?.id;
}

/** Run `fn` inside a trace; every wrapped call it makes shares one `trace_id`. Returns `fn`'s result. */
export async function withTrace<T>(fn: () => T | Promise<T>, opts: { traceId?: string } = {}): Promise<T> {
  return runWith({ traceId: opts.traceId ?? randomId(), name: active().name }, fn);
}

/**
 * Run `fn` with every wrapped call inside it recorded (and cap-scoped) under use-case `name`: the
 * key the server's per-use-case caps and the LLM-overview rollup use. Nestable; the innermost wins.
 * Precedence per call: an `lt_name` property on the request, then this, then the name the client
 * was wrapped with.
 */
export async function withUseCase<T>(name: string, fn: () => T | Promise<T>): Promise<T> {
  return runWith({ ...active(), name }, fn);
}

/** Run `fn` inside a logical span; wrapped calls nest under it in the trace tree. Nested spans
 * chain — an inner span's parent is the enclosing span. */
export async function withSpan<T>(fn: () => T | Promise<T>, opts: { spanId?: string } = {}): Promise<T> {
  const prev = active();
  return runWith(
    {
      traceId: prev.traceId ?? randomId(),
      span: { id: opts.spanId ?? randomId(), parentId: prev.span?.id, owned: false },
      name: prev.name,
    },
    fn,
  );
}

/** `[spanId, parentSpanId]` for the next recorded call, per the ownership rule: the first call in a
 * span claims the span id (parenting to the enclosing span); later calls get a fresh id under it.
 * Outside any span the call is a standalone root. */
function spanIds(): [string, string | undefined] {
  const f = active().span;
  if (!f) return [randomId(), undefined];
  if (!f.owned) {
    f.owned = true;
    return [f.id, f.parentId];
  }
  return [randomId(), f.id];
}

// ---- default client --------------------------------------------------------

let defaultLt: LightTrack | undefined;

function defaultClient(): LightTrack {
  if (!defaultLt) defaultLt = new LightTrack();
  return defaultLt;
}

// ---- call tracking ---------------------------------------------------------

/** What was decided when a call STARTED: its place in the trace and its journal breadcrumb. Identity
 * is minted at the start, so the breadcrumb a crash leaves behind and the event a completion sends
 * are the SAME span rather than two accounts of one call. */
interface Flight {
  traceId: string;
  spanId: string;
  parentSpanId: string | undefined;
  key: number | undefined;
  /** The use-case this call belongs to, and the id the admission gate drew its ticket with. */
  name?: string;
  eventId?: string;
}

/** Claim the call's identity and write its crash-surviving breadcrumb BEFORE the provider call runs.
 * Without it an auto-instrumented call was recorded only after the provider returned or raised, so a
 * process killed mid-call left no trace of it (the Python wrapper has always written one). Never
 * throws: a journal that broke a host call would be worse than the gap it closes. */
function begin(
  lt: LightTrack,
  provider: string,
  operation: string,
  model: string | undefined,
  name?: string,
  eventId?: string,
): Flight {
  const [spanId, parentSpanId] = spanIds();
  const traceId = currentTraceId() ?? randomId();
  let key: number | undefined;
  try {
    key = lt.journal.begin({ p: provider, m: model, n: name, op: operation, tr: traceId, sp: spanId, ps: parentSpanId });
  } catch {
    /* breadcrumb is best-effort */
  }
  return { traceId, spanId, parentSpanId, key, name, eventId };
}

function record(
  lt: LightTrack,
  provider: string,
  extract: Extract,
  operation: string,
  fallbackModel: string | undefined,
  latencyMs: number,
  resp: any,
  error: unknown,
  stream: boolean,
  flight: Flight,
): void {
  try {
    let model = fallbackModel;
    let input: number | undefined;
    let output: number | undefined;
    let cached: number | undefined;
    if (resp != null && !stream) {
      const [m, i, o, c] = extract(resp);
      model = m ?? fallbackModel;
      input = i;
      output = o;
      cached = c;
    }
    lt.track(provider, model, {
      inputTokens: input,
      outputTokens: output,
      cachedInput: cached,
      operation,
      name: flight.name,
      eventId: flight.eventId,
      latencyMs,
      status: error != null ? "error" : undefined,
      error: error != null ? String(error) : undefined,
      ...(error != null ? errorOpts(error) : {}),
      traceId: flight.traceId,
      spanId: flight.spanId,
      parentSpanId: flight.parentSpanId,
      tags: stream ? ["stream"] : undefined,
    });
  } catch {
    /* instrumentation must never break the host app */
  } finally {
    try {
      lt.journal.settle(flight.key); // however the call ended, its outcome is now reported
    } catch {
      /* best effort */
    }
  }
}

/** Replace `obj[key]` with a timing+tracking wrapper. Handles sync and Promise-returning methods. */
function patch(
  obj: any,
  key: string,
  lt: LightTrack,
  provider: string,
  extract: Extract,
  operation: string,
  defaultName?: string,
): void {
  const orig = obj?.[key];
  if (typeof orig !== "function" || orig.__lighttrack) return;
  const bound = orig.bind(obj);
  const wrapped: any = function (...args: any[]): any {
    const t0 = Date.now();
    // The use-case name: `lt_name` on the request wins, then an enclosing `withUseCase`, then the
    // name the client was wrapped with. `lt_name` is stripped so the provider SDK never sees it.
    let perCall: string | undefined;
    if (args[0] && typeof args[0] === "object" && "lt_name" in args[0]) {
      const { lt_name, ...rest } = args[0];
      perCall = typeof lt_name === "string" ? lt_name : undefined;
      args = [rest, ...args.slice(1)];
    }
    const useCase = perCall || active().name || defaultName || undefined;
    const first = args[0] && typeof args[0] === "object" ? args[0] : undefined;
    const stream = !!first?.stream;
    const fallback = first?.model as string | undefined;
    // Pre-spend admission, before a single token is bought. A no-op unless the client was
    // constructed with `enforce`, and it throws LightTrackBudgetExceeded rather than returning a
    // fake response — a wrapper that swallowed the call and answered `undefined` would corrupt the
    // host app's control flow far worse than a refusal it can catch.
    const eventId = lt.gate(useCase);
    const flight = begin(lt, provider, operation, fallback, useCase, eventId);
    let ret: any;
    try {
      ret = bound(...args);
    } catch (e) {
      record(lt, provider, extract, operation, fallback, Date.now() - t0, null, e, stream, flight);
      throw e;
    }
    if (ret && typeof ret.then === "function") {
      return ret.then(
        (resp: any) => {
          record(lt, provider, extract, operation, fallback, Date.now() - t0, resp, null, stream, flight);
          return resp;
        },
        (err: any) => {
          record(lt, provider, extract, operation, fallback, Date.now() - t0, null, err, stream, flight);
          throw err;
        },
      );
    }
    record(lt, provider, extract, operation, fallback, Date.now() - t0, ret, null, stream, flight);
    return ret;
  };
  wrapped.__lighttrack = true;
  try {
    obj[key] = wrapped;
  } catch {
    /* read-only property — skip */
  }
}

// ---- public wrappers -------------------------------------------------------

export interface WrapOptions {
  /** The use-case every call through this client is recorded (and cap-scoped) under. An enclosing
   * `withUseCase(...)` or a per-call `lt_name` property on the request overrides it. */
  name?: string;
}

/** Instrument an OpenAI client instance (chat, responses, embeddings). Returns the same object. */
export function wrapOpenAI<T>(client: T, lt: LightTrack = defaultClient(), opts: WrapOptions = {}): T {
  const c = client as any;
  patch(c?.chat?.completions, "create", lt, "openai", extractOpenAI, "chat", opts.name);
  patch(c?.responses, "create", lt, "openai", extractOpenAI, "chat", opts.name);
  patch(c?.embeddings, "create", lt, "openai", extractOpenAI, "embedding", opts.name);
  return client;
}

/** Instrument an Anthropic client instance (`messages.create`). Returns the same object. */
export function wrapAnthropic<T>(client: T, lt: LightTrack = defaultClient(), opts: WrapOptions = {}): T {
  const c = client as any;
  patch(c?.messages, "create", lt, "anthropic", extractAnthropic, "chat", opts.name);
  return client;
}

/** Instrument a Google GenAI client instance (`models.generateContent`). Returns the same object. */
export function wrapGemini<T>(client: T, lt: LightTrack = defaultClient(), opts: WrapOptions = {}): T {
  const c = client as any;
  patch(c?.models, "generateContent", lt, "google", extractGemini, "chat", opts.name);
  return client;
}

/** Auto-detect which of the three known SDK clients this is and instrument it. Returns the same object. */
export function wrap<T>(client: T, lt: LightTrack = defaultClient(), opts: WrapOptions = {}): T {
  const c = client as any;
  if (c?.chat?.completions || c?.responses || c?.embeddings) wrapOpenAI(client, lt, opts);
  if (typeof c?.messages?.create === "function") wrapAnthropic(client, lt, opts);
  if (typeof c?.models?.generateContent === "function") wrapGemini(client, lt, opts);
  return client;
}
