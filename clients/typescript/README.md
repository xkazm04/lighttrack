# lighttrack-client (TypeScript / JavaScript)

Fire-and-forget client for ingesting LLM call events into [LightTrack](https://github.com/xkazm04/lighttrack).
Uses the global `fetch` (Node 18+ / browsers); zero runtime dependencies. `track*` never blocks and
never throws.

**What this SDK can do, next to the other two:** the generated capability matrix in
[`clients/README.md`](../README.md#what-each-sdk-can-do) — rendered from
[`lighttrack.manifest.json`](lighttrack.manifest.json), not from prose. The behaviour it shares with
the Python and Rust clients is pinned by [`clients/contract/`](../contract/) and asserted here by
`src/contract.test.ts`.

## Install / build

```bash
cd clients/typescript
npm install      # dev: typescript only
npm run build    # emits dist/ (ESM + types)
```

You can also vendor `src/index.ts` directly. Node 22.18+/23+/24 runs the `.ts` sources without a build
step (type stripping): `node example.ts`.

## Browser use: any key you ship is public

This client runs in browsers, but a browser cannot keep a secret: every visitor can read an API key out
of your page source or the network tab. So treat a browser-held key as published. What a leaked
**project key** can do depends on its scopes (`crates/api/src/auth_scopes.rs`; four capabilities,
not RBAC — the fourth, `operate`, is for an agent that starts eval runs and never belongs in a browser):

| Scope | Lets the key |
|---|---|
| `ingest` | write events (`/v1/events`, batch, OTLP) **and enqueue relay tasks** (`POST /v1/relay/tasks`, which a device then runs) |
| `read` | read the project's stored data back: prompts, completions, scores, relay task status, `/v1/limits/status` |
| `manage` | configure the project: limits, prompts, benchmarks, datasets, rubrics |

A key minted before scopes existed reads as `["ingest","read"]`, i.e. it can read every stored prompt
and completion. **An ingest-only key exists; use it for any browser:**

```bash
lt keys create --scope ingest                       # or
POST /v1/projects/:id/keys {"scopes": ["ingest"]}
```

Even that key can still write junk events into the project (and spend its ingest budget) and enqueue
relay tasks, so rotate it if abused (`POST /v1/projects/:id/keys/:kid/rotate`) and prefer sending from
your server where you can. Because an ingest-only key cannot read, `refreshLimits()`,
`getRelayTask()` and `waitRelayTask()` with it are refused (403): admission then runs only on what
ingest responses carry, and the failed refresh is reported rather than silent.

The client prints one `console.warn` per page load when it finds an API key in a detectable browser
context (a page with a `document`, or a web worker). It is a nudge, not a refusal. Silence it with
`new LightTrack({ browserKeyWarning: false })` once the key is deliberately ingest-only (`quiet` does
not silence it; a security warning should not vanish with the routine send diagnostics).

## Configure

**Where do my events land?** Every event is attributed to a project. A **project key** pins it
server-side; otherwise the event has to name one. With neither, a **dev-mode** server files events
under a `default` project — fine for a first run — while a server with **authentication enabled**
rejects them. Set one of these as soon as you want events somewhere specific:

```bash
export LIGHTTRACK_URL=http://127.0.0.1:8787   # default; override for a remote server
export LIGHTTRACK_PROJECT=demo                # choose the project (also needed with an admin key)
# ...or instead: export LIGHTTRACK_KEY=lt_...  # a project key pins the project server-side
```

## Use

```ts
import { LightTrack } from "lighttrack-client";

const lt = new LightTrack({ source: "my-app" });   // env: LIGHTTRACK_URL / _KEY / _PROJECT
// ...or pass it explicitly, no env needed:
// const lt = new LightTrack({ project: "demo", source: "my-app" });

const resp = await openai.chat.completions.create({ model: "gpt-4o", messages: [...] });
lt.trackOpenAI(resp, { latencyMs: 120 });          // also: trackAnthropic, trackGemini, track(...)

await lt.flush();                                   // await in-flight sends before exit
```

`lt.span(provider, model)` returns a span; call `span.setOpenAI(resp); span.end()` to record latency
automatically. See `example.ts` and the repo's `clients/README.md`.

### Report what happened next

```ts
lt.track("openai", "gpt-4o", { eventId, inputTokens: 812, outputTokens: 96 });
lt.outcome("labels_applied", { eventId, value: ["bug", "p1"] });   // or { traceId }
```

`outcome(signal, opts)` reports a fact about an answer already served — a merge, an edit, a
thumbs-down — against the event or the trace. It is not a verdict (a server-side policy decides what
a signal counts as), it returns the outcome's id, and like `track` it never blocks or throws: a
malformed call is reported through the diagnostics and sends nothing. See `docs/OUTCOMES.md` in the
repo.

### Calls that die mid-flight

An event carries usage and an outcome, so it is sent when the call *finishes*. That alone would mean
a process killed mid-call (OOM killer, SIGKILL, a container eviction) leaves no record of a call that
definitely happened and definitely cost money — the exact calls you most want afterwards.

So opening a span also writes a small **crash-surviving breadcrumb**, retired on every exit path
(success and failure alike). The next client constructed with the same journal directory re-reports
anything left unsettled, as `status: "error"` with the reason spelled out and a
`lighttrack:unsettled-span` tag — never as a clean zero-cost success, because nothing ever reported
an outcome. `await lt.recovered` resolves with how many were re-reported; `await lt.close()` drains
sends and retires this process's journal on an orderly exit.

Knobs, and the honest limit: `LIGHTTRACK_JOURNAL=0` (or `new LightTrack({ journal: false })`) turns
it off; `LIGHTTRACK_JOURNAL_DIR` chooses where breadcrumbs live; `LIGHTTRACK_JOURNAL_ORPHAN_MS`
(default 300000, the same name and unit as the Python client) is how long another process's journal
must sit untouched before it is treated as abandoned; it must be a positive number, and an unusable
value is reported once and the default stays in force. Wrapped clients (`wrapOpenAI` and friends) write
the same breadcrumb as `span()`. Recovered calls carry no usage object (token counts are unknown, not
zero); the tag marks them until the server gains an interrupted status. It is a no-op outside Node — a browser has nowhere to leave a breadcrumb — and recovery
needs a later client to see that directory, so a container rescheduled onto fresh storage is not
covered unless the directory is a mounted volume.

## Why don't I see my events?

`track*` never throws — but it is not silent. A failed send emits one actionable line via
`console.warn` (stderr in Node, never stdout, which your app may be using as a protocol channel):

```
[lighttrack] no project is configured, so these events are not attributed: a dev-mode server files
them under the 'default' project, and a server with authentication enabled rejects them. To choose
where they land, set LIGHTTRACK_PROJECT=<your-project-id> ...
```

That case is reported *before* the request, so it appears on your very first `track*`. Warnings are
rate-limited to one line per error kind per 60 s, so a hot loop costs one line, not thousands.

Silence them with `LIGHTTRACK_QUIET=1` or `new LightTrack({ quiet: true })`.

## Test

```bash
cd clients/typescript && npm install && npm test   # also: npx tsc --noEmit -p tsconfig.json
```

## Auto-instrument (one line)

Skip the per-call `track*`. Wrap a provider SDK client once and every call is captured automatically
(model, usage, latency, trace ids). `withTrace` shares a `trace_id`; `withSpan` nests `parent_span_id`:

```ts
import { wrapOpenAI, wrapAnthropic, wrapGemini, withTrace, withSpan } from "lighttrack-client";

const openai = wrapOpenAI(new OpenAI());   // drop-in: same client object back, now observed
await withTrace(async () => {
  await openai.chat.completions.create({ ... });   // auto-tracked (trace root)
  await withSpan(async () => {
    await openai.chat.completions.create({ ... });  // auto-tracked (child span)
  });
});
```

Name the use-case (the key per-use-case caps and the overview rollup use) with
`wrapOpenAI(client, lt, { name: "summarize" })`, `withUseCase("summarize", fn)`, or an `lt_name`
property on one request (stripped before the provider sees it). Under `enforce`, `lt.admit()`
returns a verdict whose `checked` is `false` when it admitted only because no current evidence
existed (fail-open), which is not the same as checked-and-clean. A refused call is recorded only
with `recordBlocked: true` (off by default: the event costs an ingest write against the cap that
refused it); otherwise it is reported once a minute through `console.warn`.

`wrap(client)` auto-detects which of the three SDKs it is. Best-effort: instrumentation never throws
into your app. In Node, trace context follows each async flow (`AsyncLocalStorage`), so concurrent
`withTrace` calls never see each other's ids, and a call's span id is claimed when it starts. In
browsers and edge runtimes (no `node:async_hooks`; `contextMode()` returns `"global"`) the context is one
shared value swapped around the awaited callback: correct for sequential awaits, wrong for interleaved
flows, so pass an explicit `traceId` / `spanId` to `withTrace` / `withSpan` for each concurrent flow there.

## Relay tasks (offline device work)

Enqueue heavy, offline-tolerant LLM tasks for the enrolled local device running `lt-agent`
(executed via Claude Code on subscription; see `docs/RELAY.md`). Unlike `track*` telemetry these
are functional calls: they resolve with the task and throw `RelayError` on failure.

```ts
const task = await lt.relayTask("xprice/reprice-summary", {
  payload: { sku: "A-1" },
  idempotencyKey: "order-42",
});
const done = await lt.waitRelayTask(task.id);   // optional poll; prefer the connector push
if (done.status === "succeeded") console.log(done.result);
```
