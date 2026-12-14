# lighttrack-client (Python)

Fire-and-forget client for ingesting LLM call events into [LightTrack](https://github.com/xkazm04/lighttrack).
Stdlib only (no third-party dependencies); sends happen on a background thread and never raise into
your app.

**What this SDK can do, next to the other two:** the generated capability matrix in
[`clients/README.md`](../README.md#what-each-sdk-can-do) — rendered from
[`lighttrack.manifest.json`](lighttrack.manifest.json), not from prose. The behaviour it shares with
the TypeScript and Rust clients is pinned by [`clients/contract/`](../contract/) and asserted here by
`tests/test_contract.py`.

## Install

```bash
pip install ./clients/python      # or: pip install lighttrack-client (once published)
```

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

```python
from lighttrack import LightTrack

lt = LightTrack(source="my-app")           # reads LIGHTTRACK_URL / LIGHTTRACK_KEY / LIGHTTRACK_PROJECT
# ...or pass it explicitly, no env needed:
# lt = LightTrack(project="demo", source="my-app")

resp = openai_client.chat.completions.create(model="gpt-4o", messages=[...])
lt.track_openai(resp, latency_ms=120)      # also: track_anthropic, track_gemini, generic track(...)

lt.close()                                  # flush at shutdown (auto-runs at exit too)
```

`with LightTrack() as lt:` flushes on exit. `lt.span(provider, model)` times a call and tracks it
automatically. See `example.py` for a runnable demo and the repo's `clients/README.md` for details.

### Report what happened next

```python
lt.track("openai", "gpt-4o", event_id=eid, input_tokens=812, output_tokens=96)
lt.outcome("labels_applied", event_id=eid, value=["bug", "p1"])   # or trace_id=...
```

`outcome(signal, ...)` reports a fact about an answer already served — a merge, an edit, a
thumbs-down — against the event or the trace. It is not a verdict (a server-side policy decides what
a signal counts as), it returns the outcome's id, and like `track` it never blocks or raises: a
malformed call is reported on stderr and sends nothing. See `docs/OUTCOMES.md` in the repo.

### Calls that die mid-flight

An event carries usage and an outcome, so it is sent when the call *finishes*. That alone would mean
a process killed mid-call (OOM killer, SIGKILL, a container eviction) leaves no record of a call that
definitely happened and definitely cost money — the exact calls you most want afterwards.

So a span also writes a small **crash-surviving breadcrumb** when it opens, and retires it on every
exit path. The next LightTrack client to start with the same journal directory re-reports anything
left unsettled, as `status="error"` with the reason spelled out and a `lighttrack:unsettled-span`
tag — never as a clean zero-cost success, because nothing ever reported an outcome.

Knobs, and the honest limit: `LIGHTTRACK_JOURNAL=0` (or `LightTrack(journal=False)`) turns it off;
`LIGHTTRACK_JOURNAL_DIR` chooses where breadcrumbs live; `LIGHTTRACK_JOURNAL_ORPHAN_MS` (default
300000, the same name and unit as the TypeScript client) is how long another process's journal must sit
untouched before it is treated as abandoned. It must be a positive number: an empty, zero, negative or
non-numeric value is reported on stderr and the default stays in force, so a typo never makes a live
process's journal look abandoned. `LIGHTTRACK_JOURNAL_ORPHAN_SECS` is a deprecated alias (seconds), read
only when the `_MS` setting is absent. Records are shared with the TypeScript client (start times in epoch
milliseconds; older seconds-based Python records are still read). Recovered calls carry no usage object
(token counts are unknown, not zero); the `lighttrack:unsettled-span` tag marks them until the server
gains an interrupted status.
Recovery needs a later client to see that directory — a container that dies and is rescheduled onto
fresh storage is not covered unless you point the directory at a mounted volume.

## Why don't I see my events?

`track*` never raises — but it is not silent. A failed send writes one actionable line to **stderr**
(never stdout, which your app may be using as a protocol channel):

```
[lighttrack] no project is configured, so these events are not attributed: a dev-mode server files
them under the 'default' project, and a server with authentication enabled rejects them. To choose
where they land, set LIGHTTRACK_PROJECT=<your-project-id> ...
```

That case is reported *before* the request, so it appears on your very first `track*`. Warnings are
rate-limited to one line per error kind per 60 s, so a hot loop costs one line, not thousands.

Silence them with `LIGHTTRACK_QUIET=1` or `LightTrack(quiet=True)`.

## Test

```bash
cd clients/python && python -m unittest discover tests
```

## Auto-instrument (one line)

Skip the per-call `track*`. Patch the installed provider SDKs globally with a single import, or wrap
one client instance — every call is then captured automatically (model, usage, latency, trace ids):

```python
import lighttrack.auto                  # patch OpenAI / Anthropic / Gemini SDK clients globally
resp = openai_client.chat.completions.create(...)   # auto-tracked

# ...or instrument a single client instance and group calls into a trace:
from lighttrack import wrap, trace, span
client = wrap(openai_client)
with trace():                           # calls inside share one trace_id
    client.chat.completions.create(...)
    with span():                        # calls inside link to it via parent_span_id
        client.chat.completions.create(...)
```

Trace context propagates via `contextvars`. Best-effort: instrumentation never breaks your call.

Name the use-case (the key per-use-case caps and the overview rollup use) with
`wrap(client, name="summarize")`, `with use_case("summarize"):`, or `lt_name="summarize"` on one call
(stripped before the provider sees it). Under `enforce=`, `lt.admit()` returns a verdict whose
`checked` is `False` when it admitted only because no current evidence existed (fail-open), which
is not the same as checked-and-clean. A refused call is recorded only with `record_blocked=True`
(off by default: the event costs an ingest write against the cap that refused it); otherwise it is
reported once a minute on stderr.

## OpenTelemetry spans → LightTrack (OTLP/JSON)

The OpenTelemetry Python SDK's OTLP exporters send protobuf; LightTrack's `/v1/traces` takes JSON.
`JsonSpanExporter` is the missing exporter, standard library only (the SDK itself is yours to
install):

```python
from opentelemetry import trace
from opentelemetry.sdk.trace import TracerProvider
from opentelemetry.sdk.trace.export import BatchSpanProcessor
from lighttrack import JsonSpanExporter

provider = TracerProvider()
provider.add_span_processor(BatchSpanProcessor(JsonSpanExporter()))  # LIGHTTRACK_URL / LIGHTTRACK_KEY
trace.set_tracer_provider(provider)
```

GenAI spans become events; MCP `tools/call` spans become tool-call rows (see `docs/OTLP.md`). A
refused or unreachable endpoint is a `FAILURE` result and one stderr line, never an exception.

## Relay tasks (offline device work)

Enqueue heavy, offline-tolerant LLM tasks for the enrolled local device running `lt-agent`
(executed via Claude Code on subscription; see `docs/RELAY.md`). Unlike `track*` telemetry these
are functional calls: they return the task and raise `RelayError` on failure.

```python
task = lt.relay_task("xprice/reprice-summary", {"sku": "A-1"}, idempotency_key="order-42")
task = lt.wait_relay_task(task["id"])       # optional poll; prefer the action's connector push
if task["status"] == "succeeded":
    print(task["result"])
```
