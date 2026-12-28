# Judging whole traces

`lt-runner score-traces` judges completed traces of one project and stores each verdict on the
trace. By default the judge reads the root span: its input and its output. That is enough for a
single call. For an agent it hides the work, because the tool calls and the steps between them are
in other spans.

Three options change that. Without them the command does exactly what it did before they existed.

| Option | What it does |
|---|---|
| `--evidence trace` | The judge reads every step of the run instead of the root exchange |
| `--screen model:<judge spec>` | Every settled trace is looked at first, and the judge reads them in the order that look suggests |
| `--budget N` | The judge reads at most N traces per cycle. Needs `--screen` |

```bash
# What would it cost? Calls no model, stores nothing.
lt-runner score-traces --project proj-a --rubric-id r-1 \
  --evidence trace --screen model:haiku --budget 20 --plan

# One cycle.
lt-runner score-traces --project proj-a --rubric-id r-1 \
  --evidence trace --screen model:haiku --budget 20 --once
```

`--screen` and `--evidence trace` need an API that serves `/v1/trace-screens`. Against an older one
the command stops with an error before it calls a model, with `--interval` too.

## What the judge reads with `--evidence trace`

The run is written out as text, oldest step first, as `[step 1]`, `[step 2]` and so on.

- **Each message appears once.** An agent sends its whole history again with every call, so the
  stored spans repeat it many times over. Only what a step added is printed.
- **Tool calls and results are printed** from the messages, in the OpenAI, Anthropic and Gemini
  shapes. Plain strings are printed as they are.
- **An unknown shape is printed as JSON**, so nothing is dropped because it was not recognised. The
  exception is long base64 data, which is replaced by its size and a fingerprint.
- **A long run is shortened** to 60,000 characters. The first request and the final answer stay
  whole where they fit, and every cut is marked with how much was removed.

A trace whose spans stored no text cannot be judged. It is not scored, and the cycle prints how many
there were. If that is all of them, the application does not record input and output, or the
project's redaction removes them.

The verdict records which evidence it was made over. A verdict on the root exchange does not count
as one on the whole trace, or the other way round, so changing `--evidence` judges those traces
again. A whole-trace verdict becomes stale when any step changes, and a later cycle judges the trace
again.

A rubric's deterministic dimensions check the same text the judge reads. With `--evidence trace`, a
`json_valid` or `regex` dimension runs over the whole written-out run and not over the final answer.

## Ask one question at a time

A rubric that asks for a right outcome *and* for no broken rule on the way gives one verdict for both, and
you cannot tell which it was. If you compare the judge with a label, ask what the label asks. In
[Lab #4](LAB.md) a judge asked only how the run ended agreed with a benchmark's own check at κ 0.74 and 0.84.
Its rubric is [`rubric-outcome.txt`](../cases/trace-screening/rubric-outcome.txt); put the process in a second
rubric.

## The screener

`model:<judge spec>`, for example `model:openai/gpt-5-mini`, makes one small call per trace. The
model gets up to 24,000 characters of the run and the hints below, and answers with a suspicion from 0 to 1
and one sentence. Use the number to order traces. It is not a probability. The text of the trace is fenced
as untrusted, as it is for the judge.

In [Lab #3](LAB.md), a small model reading every run found 25% of all failures when 10% of runs were judged,
against 10% for random picks and 39% for a perfect one.

The hints are found without a model and stored as the screen's `signals`:

| Signal | Raised when |
|---|---|
| `error_span`, `timeout_span` | a span ended in an error or a timeout |
| `tool_error` | a recorded tool call failed |
| `retry` | the same input was sent again after it failed |
| `repeated_call` | the same input was sent again after it succeeded, or the same tool was called with the same arguments |
| `no_final_answer` | the run ends without an answer |
| `truncated_answer` | the last answer was cut off by a length limit |
| `length_outlier`, `cost_outlier`, `step_outlier` | far above the other traces in the same cycle. Needs at least 8 traces, and cost needs every span priced |

**The hints are not a screener.** v0.0.14 had a free `--screen rules` that ranked by them alone. On 1,368
labelled runs it found failures no better than picking at random, also after we tried to improve it
([Lab #4](LAB.md)), so it was removed and the option is refused with an error. For a free sample use
`--sample-every N`, and `--errors-always` for the runs that ended in an error. A trace that is judged although its screening call
failed is still recorded under `rules/1`.

A screen is stored with a digest of the evidence it was made over. The same trace is not screened
again until it changes. If one screening call fails, that trace has no suspicion in this cycle and
the others go on. If every call fails and nothing was judged, the cycle fails.

A screen is never stored as a score. It does not appear in score averages, it cannot raise a
score-drop alert, and the trace still counts as not judged.

## Which traces are judged

1. **A random slice**, `--random-share` of the budget (default 0.2, at least one trace). It is
   chosen by a hash of the trace id, so every worker picks the same traces whatever their suspicion.
2. **Error traces**, when `--errors-always` is set.
3. **The most suspicious of the rest**, until the budget is used.

`--budget` is a hard ceiling and includes the error traces. Without it, every screened trace is
judged. It counts traces: an answer that does not parse is asked for once more, and a rubric can
take more than one call per trace.

Each admission is stored on the screen as `admitted_by`: `random`, `error` or `suspicion`. It is
stored before the judge runs, so it stays there when the judge call then fails.

**Estimate a failure rate from the `random` traces only.** The others were chosen because they looked
bad, so their failure rate is higher than that of your traffic. For the same reason, a trace in the
random slice that an earlier cycle judged on suspicion is relabelled `random`: without it the slice
would lose its worst traces.

## Cost

- Before the first call, a screened or whole-trace cycle prints how many calls it may make and
  about what they cost. The token counts assume 4 characters per token, so a run made mostly of JSON
  costs more than the estimate.
- `--plan` prints that estimate for one cycle and exits.
- After the cycle, spend is printed for each stage. A subscription seat is shown at list price and
  not counted as billed. A model without a price is reported as undercounted.
- `--max-cost` covers both stages of a cycle. When it is reached, no new call starts, calls already
  running finish, and the cycle prints `PARTIAL` with the number of calls not made. With
  `--interval`, both limits apply to each cycle.

## From the job queue

`--via-queue` accepts the same options, except `--plan`. A `score_traces` job or schedule takes them
in its payload, all optional:

```json
{ "project": "proj-a", "rubric_id": "r-1",
  "evidence": "trace", "screen": "model:haiku", "budget": 20, "random_share": 0.2 }
```

The job's result gets a `stages` object with the counts and the spend of each stage.
