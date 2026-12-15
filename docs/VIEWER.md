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
lt demo                   # seeds the recorded Lab #2 run; its "Next:" block starts with the viewer URL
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

All pages are GET, server-rendered, and work without JavaScript. Each one is a URL you can share or reload: all of a view's state is in the query string.

| Page | URL | Params |
|---|---|---|
| Overview | `/ui/` | `project`, `benchmark`, `run` (drill-in), `case`, `filter` (`failed`/`disagree`), `sort`, `dir` |
| Runs | `/ui/runs` | `project`, `benchmark`; optional `a`, `b` to preselect the compare pair |
| Diff | `/ui/diff` | `project`, `benchmark`, `a` (baseline run id), `b` (compared run id), `filter` (`flipped`/`worse`/`better`), `case` (opens that case) |
| Judge | `/ui/judge` | `project`, `benchmark`, `judge` (default: the benchmark's judge), `rubric_id` (default: the benchmark's rubric), `dimension` (default: the dimension last calibrated; `_overall` = the overall verdict) |
| Tools | `/ui/tools` | `project`, `benchmark` (a tool-use suite), `window` (`24h`/`7d`/`30d`/`all`; default `7d`) |

When `project`/`benchmark` are omitted, a page uses the most recently active benchmark the key can read, as the overview does.

Tabs under the top bar: **Overview · Runs · Judge · Tools**. The diff opens from Runs (and shows as `Runs › Diff`). Switching benchmark in the switcher keeps you on the same view (from a diff you land on the new benchmark's Runs).

### Runs (`/ui/runs`)
Every run of the benchmark, newest first: started (relative, absolute on hover), run id, target, status, n, mean (with 95% CI when reported), pass rate, cost, p50 latency, and the judge that scored it with that judge's trust. Pick **A** (baseline) and **B** with the radio columns and press **Compare A → B**; it is a plain GET form to `/ui/diff`. Each row whose target has an earlier finished run has a **vs previous** link. Clicking a target opens that run's cases on the overview. While any run is unfinished the list re-reads itself every 5 s and stops once all are done; your A/B selection survives the refresh.

### Diff (`/ui/diff`)
A is always the older run (the baseline) and B the newer; if you name them the other way round the page swaps them. With no `a`/`b`, the default is the newest finished run that has an earlier finished run of the same target, compared with that earlier run. If there is no such pair, it uses the newest two runs. If only one of `a`/`b` is given, the other is the previous run of the same target.

- **Run cards**: A and B side by side, with target, run id, start time, n, mean, pass rate, judge and status. When the run belongs to the benchmark's newest comparison and enough of its cases carry human labels, a line under the card reads **Corrected by labels**: the pass rate a person would have given, its 95% interval, and how many cases were labelled (see [CALIBRATION.md](CALIBRATION.md), "Corrected pass rate"). The judged pass rate stays where it is; no verdict on the page reads the corrected one.
- **Verdict**: the result of the shared paired test (`lighttrack_core::stats::paired_compare`, two-sided paired z, α = 0.05). It shows the direction, mean Δ (B − A), p, the number of paired cases, and how many cases were dropped and why.
- **Dimensions**: the mean of each judge dimension in A and in B, and Δ.
- **Cases**: paired by case index. Each row shows A's score and pass/fail, B's score and pass/fail, Δ, and a `pass → fail` or `fail → pass` marker. Filter with **All / Flipped / Worse / Better**. Opening a case shows the input once, then both answers side by side and both judges' reasoning.

### Judge (`/ui/judge`)
- The full Judge Card: verdict, κ against the bar, the pairs it was measured on, provenance, Pearson/MAE/RMSE.
  When the record carries one, the card prints the 95% interval on κ under the gauge and says
  whether it is **decided** (entirely on one side of the bar) or **undecided**, with the forecast of
  how many more labels would decide it. The same line appears on the overview's Judge Card.
- **κ over time**: one chart per dimension on record for this judge and rubric. The trust bar is dashed. A filled dot was trusted when it was measured. Click a dimension to switch the card to it.
- **The trust rule**, checked against the newest record: κ ≥ bar (never below 0.60), ≥ 30 pairs, ≥ 10 human labels in each class. The rule card also says whether the server computed κ or a client posted it.
- **Where the judge and people disagree**: across the newest 20 runs scored by this judge, every case where the judge's value and the human label fall on opposite sides of the calibration threshold (default 0.50). **Open case** goes to that case in the overview drill-in.
- An uncalibrated judge shows the `lt judges calibrate --from-labels …` command. It is never shown as trusted.

### Tools (`/ui/tools`)
Each MCP tool's production numbers beside its tool-use eval, one row per tool: server, calls, errors,
error rate, p95 and last seen from the `tool_calls` the server exported (see
[MCP_BUILDER.md](MCP_BUILDER.md#connecting-a-server-to-lighttrack)), then eval cases passed and the
eval pass rate from the benchmark's newest run whose report lists cases (a run that has not got that
far does not blank the eval side). Cases count under the tool they expect first; the cases that
expect no call are one `(no call)` row, read as *negative cases*. The **Reading** column says, without a threshold,
what the row shows: *clean*, *passes eval, errors in production*, *fails eval, clean in production*,
*fails both*, *not called in production* or *no eval case*. The window links (**24h · 7d · 30d ·
all**) narrow the production side only. On a backend that records no tool calls (Firestore) the page
says so instead of showing every tool as uncalled. `lt mcp report --benchmark` prints the same join.

### What each label means

**Judge trust** (all pages): *Trusted* means it meets the trust rule. *Untrusted* means it was measured and failed, and the reasons are listed. *Uncalibrated* means it has never been measured against people. It is not trusted.

**Run status** (Runs, Diff):
- *passed*: the run cleared its baseline.
- *regressed*: the run fell below its baseline.
- *no baseline*: the run finished with nothing comparable to hold it to, so it is unverified. Legacy statuses like `completed` also read as this; the raw status is shown in the tooltip.
- *partial*: a cost ceiling or an operator cut the run short. This includes `cancelled`.
- *running*: the run has not finished.
- *errored*: the run failed.

*passed* and *regressed* are the judge's claims. If the judge is untrusted or uncalibrated, they are drawn as a dashed **lead** and never in green.

**Diff verdict**, weakest to strongest:
- *Not comparable: the judge or rubric changed*: the two runs' reports pin a different `judge_model` or `rubric_id`. No direction is shown. A pin that only one run carries does not count as a change.
- *Unpairable*: no test could run, because fewer than two cases are shared or a case id is duplicated. The reason is shown.
- *No significant change*: p ≥ α.
- *Lead: B looks better/worse than A*: the test moved, but the judge is untrusted or uncalibrated.
- *B is better / worse than A*: the test moved and the judge is trusted. Only this verdict is green (better) or red (worse).

**Cost**: *unpriced* means no case in the run carried a price. It is never shown as $0.

### Theme
The top bar has a toggle that cycles **System → Light → Dark**. The choice is kept in this browser's `localStorage` (`lighttrack.theme`) and applied by a small head script before the first paint, so there is no flash. Without JavaScript the page follows the system setting and the toggle is hidden.

### Keyboard
- Every control is a link, button, radio or native `<details>`, so Tab and Enter/Space work everywhere.
- On the overview, ↑/↓ walk the matrix rows and Esc closes the switcher, then the drill-in.
- Cases on the diff open with Enter/Space on their summary row.

### States (every page)
- **Loading**: the top progress bar. Diff case bodies show a skeleton until they load.
- **Empty**: no benchmark yet. The page shows the `lt demo` command; the Runs page also shows `lt-runner bench --benchmark <id>`.
- **Diff needs two runs**: shown when there are fewer than two runs or A = B, with a link back to Runs.
- **Not found**: an unknown benchmark or run id (404).
- **Error**: the failing handler's message and a Retry link.
- **401**: in enforced mode, the read-key prompt.
- **403**: the key cannot read that project.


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
