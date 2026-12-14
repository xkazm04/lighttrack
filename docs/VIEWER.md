# The local web viewer

`lighttrack-api` serves a read-only web viewer at **`/ui/`**. It exists for one moment: a judge
scored a case, and you want to know **why it scored that**. The answer is one case's input, the
candidate's answer, the rubric's dimensions, the judge's reasons, and whether that judge has earned
trust for this rubric, on one screen. `lt` and the MCP server can reach every one of those facts, but
one JSON object at a time; a dashboard over the store (Grafana, Looker Studio) shows trends, not a
single verdict's reasons. The decision record is **D29** in [DECISIONS.md](DECISIONS.md), which
supersedes D2's "no web UI".

What it is not: a write surface (no page creates, edits or deletes anything), a spend dashboard, or a
hosted product. It is server-rendered HTML (maud) with vendored htmx (2.0.11, 0BSD) compiled into the
API binary: no Node toolchain, no client build, nothing fetched from another origin.

## Opening it

```bash
lighttrack-api            # SQLite in ./data, unauthenticated on loopback, http://127.0.0.1:8787
lt demo                   # seeds the recorded Lab #1 run; its "Next:" block starts with the viewer URL
lt ui                     # checks the API, prints http://127.0.0.1:8787/ui/ and opens it
```

Or browse to <http://127.0.0.1:8787/ui/> directly (`/` redirects there).

`lt ui` uses the same `--base` / `LIGHTTRACK_URL` as every other verb. It asks `/health` first; if
nothing answers it prints how to start the API and exits 1 rather than opening a dead page.
`lt ui --no-open` prints the URL without opening a browser. The browser is launched without a shell
(`rundll32 url.dll,FileProtocolHandler` on Windows, `open` on macOS, `xdg-open` on Linux, the URL as
one argument) and only for an `http`/`https` URL; if launching fails, `lt ui` prints the URL and a
hint, and exits 0.

## Pages

All pages are `GET`, all under `/ui/`, and every one is a plain link: the query string carries the
whole state, so a page can be bookmarked or pasted.

| Route | What it shows | Query |
|---|---|---|
| `/ui/` | Overview: the benchmark's target matrix and its Judge Card, with a drill-in to a run's cases | `project`, `benchmark` |
| `/ui/runs` | The benchmark's runs | `project`, `benchmark` |
| `/ui/diff` | Run-to-run diff, with the CI gate's paired per-case test | `project`, `benchmark`, `a`, `b` (run ids) |
| `/ui/judge` | The full Judge Card | `project`, `judge`, `rubric_id`, `dimension` |

<!-- WP3 pages -->

## The answers on the page

A case view shows the answer that was judged, from the first of these that exists:

1. `score.detail.candidate.text`: the answer `lt-runner bench` kept on the score (marked
   "truncated" past 8192 characters);
2. the ingested event's `output` (how `lt demo`'s recorded answers arrive);
3. the benchmark's own `dataset[i].output` (simple and rubric modes judge that text);
4. otherwise the page says **"Answer not stored for this run"**: a missing answer means it was not
   kept, never that the model said nothing.

`lt-runner bench` keeps answers by default; `--no-store-answers` leaves `candidate` off every score of
the run (use it when model output must not leave the machine that produced it). The API caps a posted
`candidate` at 8192 characters on insert too, whoever posts it.

| Run / score kind | `detail.candidate` |
| --- | --- |
| Compare mode (`compare_cell`): model targets, `http:` targets, `bench --spec` | stored |
| Compare mode with `--gen-samples N > 1` | the **first** judged draw; the score is the mean over all N |
| Simple and rubric mode (`bench_case`) | absent: the judged text is the case's own `output` |
| Pairwise games (`pairwise_game`) | absent: a game weighs two answers |
| Trace/event scoring, calibration probes, scores written before this change | absent |
| Queued benchmark jobs (`serve` worker) | stored (the job payload has no opt-out yet) |

## The diff page and the CI gate

`/ui/diff` runs the CI gate's own paired per-case test (`lighttrack_core::stats::paired_compare`:
per-case deltas paired by case id, two-sided z, alpha 0.05), so "worse" on the page and "regressed" on
a PR comment come from one piece of code. Two honest differences:

- The gate also tests the run against the benchmark's `baseline_score`, and corrects for the number of
  targets in a compare run (Bonferroni). The page compares exactly two runs, so it can call one
  target's change significant where a multi-target gate run would not.
- When the runs share fewer than two cases, the page prints no mean delta at all: one difference has
  no spread, and a number would read as a direction the test never established. A partial overlap is
  tested on the shared cases and says so.

## Auth

The viewer has no auth of its own. Every page reads through the API's own `/v1` handler functions,
called with the browser's request headers, so a page shows exactly what `curl` with the same key
would get: the same authentication, the same key scopes, the same per-project tenancy inside the
store query.

- **Unauthenticated on loopback** (the zero-config `lighttrack-api` boot): no key is asked for. The
  API serves only requests whose `Host` names this machine (`localhost`, `127.0.0.0/8`, `[::1]`), so a
  web page on another origin cannot reach the viewer through DNS rebinding.
- **Enforced** (`LIGHTTRACK_AUTH_MODE=enforced`): the page asks for a key. A project key with the
  `read` scope is enough to read that project; an admin key reads every project. The key is kept in
  the tab's `sessionStorage` (gone when the tab closes) and sent as `Authorization: Bearer` on the
  page's own requests. It is never put in a URL, never set as a cookie, and never written into the
  served HTML. A keyless page load is answered with the key prompt before any credential check, so
  opening the page is not counted as a failed login by the auth throttle.

Because no page writes, there is no write path to gate and no form a cross-site request could submit.

## Response headers

Every viewer response carries:

- `Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'
  data:; connect-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'`: no inline
  script or style, nothing from another origin, no framing.
- `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `X-Frame-Options: DENY`.
- Pages and fragments: `Cache-Control: no-store` (they are somebody's data, read with somebody's key).
  Static assets (`/ui/assets/…`) carry a content hash in their URL and are cached as immutable.

## Why `/ui` is not in the contract table

`crates/contract`'s endpoint table (rendered as [API.md](API.md)) lists the API's `/v1` operations:
JSON in, JSON out, each with the capability a key needs, and it generates OpenAPI, the MCP catalog
and the CLI's coverage from that list. The `/ui` routes are not operations of that kind. They serve
HTML, declare no access rule of their own, and hold no data path of their own: every read goes
through a `/v1` handler, which carries the contract's access rules. Listing them would add rows that
OpenAPI, MCP and the SDKs cannot use, and a second access entry for data the `/v1` rows already
guard. So the viewer router is merged next to the contract router, outside its access layer, and
inside the loopback `Host` guard like every route.
