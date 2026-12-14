# Outcomes — what happened to an answer after it was served

A judge scores an answer when it is produced. What the world did with that answer arrives later and
somewhere else: the maintainer applied different labels, the support agent rewrote the reply before
sending it, the pull request was merged or reverted, the user clicked thumbs-down. Those facts are
the cheapest ground truth an application has, and most of it is thrown away.

The **outcome ledger** keeps it. An outcome is one row: *this signal was observed about that event
(or that trace), with this value, at this time*.

```json
{
  "id": "o-7f3a",
  "subject": "event:9c1e…",
  "signal": "labels_applied",
  "value": ["bug", "p1"],
  "actor": "maintainer-7",
  "source": "sdk",
  "observed_at": "2026-12-01T10:00:00Z"
}
```

## An outcome is a fact, not a verdict

Nothing on the row says whether the answer was good. `signal` is a name in the application's own
vocabulary — `merged`, `sent_edited`, `thumb` — and `value` is whatever detail goes with it. What a
signal *counts as* is decided separately, by a project-level policy that only a `manage` key can
write.

That split is why the write door takes the **ingest** key. A label is a verdict, and the label door
refuses ingest keys on purpose: the key embedded in a shipped app must not be able to move ground
truth. An outcome is a report of something that happened, from the only party that saw it. The app
can say "the user edited the reply"; it cannot say "and therefore the answer failed"
(`D-residue-3` in [DECISIONS.md](DECISIONS.md)). An app can still report facts that did not happen
— an outcome is as trustworthy as the application that posts it, and the row's `source` and `actor`
say who that was.

The key an *agent* holds is the other case. A key carrying `operate` is refused here with 403
`ground_truth`, as it is on every route that can change what was measured: the thing under
evaluation does not get to report its own results.

| Key | `POST /v1/outcomes` | `GET /v1/outcomes` |
|---|---|---|
| `ingest` | yes | no (needs `read`) |
| `read` only | 403 | yes |
| `read` + `operate` | 403 `ground_truth` | yes |
| admin | yes — must name `project_id` | yes |

## Reporting one

**From the SDK** — the same client, the same key, fire-and-forget like `track`:

```python
lt.track("openai", "gpt-4o", event_id=eid, input_tokens=812, output_tokens=96)
# … later, when the world has answered …
lt.outcome("labels_applied", event_id=eid, value=["bug", "p1"], actor="maintainer-7")
```

```ts
lt.outcome("sent_edited", { traceId, value: finalText });
```

```rust
client.outcome(OutcomeReport::event(&event_id, "merged"));
```

**From a shell or a script:**

```bash
lt outcomes add --subject event:9c1e… --signal merged
lt outcomes add --subject trace:4b2d… --signal thumb --value 0 --actor user-7
```

**Over HTTP:** `POST /v1/outcomes`

| Field | | |
|---|---|---|
| `subject` | required | `event:<id>` or `trace:<id>` |
| `signal` | required | one token, at most 200 bytes |
| `value` | optional | any JSON, at most 16 KiB |
| `actor` | optional | who or what did it; provenance only |
| `observed_at` | optional | RFC3339; defaults to the server's clock |
| `id` | optional | your own id — see *Replays* |
| `source` | optional | `sdk` (default), `cli`, or `connector:<name>` |
| `project_id` | admin key only | a project key derives it |

### Which subject

Name the **event** when you have its id — the SDKs let you choose it (`event_id=` on `track`), so
an application can keep it next to whatever it showed the user.

Name the **trace** when the unit that succeeded or failed is a whole run, or when the event id is
not yours to know: `lt-gateway` mints one event per attempt and returns only
`x-lighttrack-request-id`, which is the trace id of the request ([GATEWAY.md](GATEWAY.md)).

The subject is not checked against stored events. Telemetry is sent asynchronously, so an outcome
can legitimately arrive before the event it is about.

`tool_call:<id>` is **reserved**. It is refused with a 400 that says so, rather than accepted and
filed where nothing reads it; report feedback on a tool call against the trace it ran in.

### Replays

Send your own `id` and the write is replay-safe under the same rule as scores and labels
([API.md](API.md), "Replays"): the identical body is answered 200 with the stored row, and a
different body under the same `id` is a 409. A replay that left `observed_at` to the server is
compared without it — the client could not have known what it was given. The SDKs always send an
id (one is minted when you pass none), so a retried POST is never a second row.

## Reading them

```bash
lt outcomes list --signal merged --since 2026-12-01T00:00:00Z
lt outcomes list --subject trace:4b2d…
```

`GET /v1/outcomes` takes `project`, `subject`, `signal`, `since` (inclusive) and `until`
(exclusive) on `observed_at`, `limit` (default 100, at most 1000) and `cursor`. Rows come newest
observed first; the response is `{ "outcomes": [...], "next_cursor": … }`, and `next_cursor` is
present only when the page was full. The MCP tool is `list_outcomes` (read-only).

## Backends

The ledger is the `outcomes` store surface: SQLite and Postgres serve it, Firestore does not and
both routes answer 501 there ([PARITY.md](PARITY.md)).

## Not in this document yet

Turning outcomes into labels — the policy that maps signals to verdicts, the settle window, and the
judge-agreement number that follows from it — is the next milestone of this track and is described
here when it lands. Until then the ledger records and lists; nothing reads it to decide anything.
