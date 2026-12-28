# Failure modes: naming how traces go wrong, and marking which ones do

A mean score says how often an application's answers are bad. It does not say *how* they are bad,
and that is what decides what to fix. A **failure-mode list** names the ways one project's traces go
wrong, written from its own traces rather than from a generic list. Once a list is frozen, each
trace can be marked with the modes it shows, and the modes counted.

Two commands do this. Both run in `lt-runner`, because both call a model:

| Command | Reads | Writes |
|---|---|---|
| `lt-runner failures propose` | settled traces, with no list in hand | a **draft** list |
| `lt-runner failures tag` | settled traces and one **frozen** list | one annotation per trace |

Between them somebody reads the draft and freezes it (`lt failures show <id>`,
`lt failures freeze <id>`). Neither command ever freezes a list.

```bash
lt-runner failures propose --project shop --name agent --plan     # what it would read and cost
lt-runner failures propose --project shop --name agent            # posts a draft
lt failures show <id>                                             # read it
lt failures freeze <id>                                           # from here it cannot change
lt-runner failures tag --project shop                             # one haiku call a trace
lt failures summary --project shop
```

## Proposing a list

1. **Choose traces.** `--random-share` of `--max-traces` (30% of 60) is drawn from all settled
   traces without looking at how they went. The rest is traces that errored or that a stored verdict
   failed. Known failures are where most modes are, but they only re-find what a judge can already
   see; the random share is the only way a failure nobody flagged can get on the list. When fewer
   failing traces exist than there is room for, fewer are read. The search covers the newest
   `5 x --max-traces` settled traces (no new event for two minutes).
2. **One note per trace.** The model reads the whole trace and writes in its own words what went
   wrong, or that nothing did. The prompt names no kind of failure, not even as an example: a
   category suggested there is one every note is bent towards.
3. **Notes into modes.** Notes are grouped in batches of up to ten into modes, each with a key, a
   title, a definition and *exclusions*: what looks like this mode and is not. One last call over the
   whole list folds duplicates together and sharpens the exclusions.
4. **Stop at saturation.** After `--saturate-after` traces in a row (15) that add no new mode, it
   stops reading. The draft records `traces_read` and `last_new_mode_at`. When the second is close to
   the first, the list was still growing: raise `--max-traces`.

What the model may not do: every example trace on a mode is one the run read, because the model
cites notes by number and the program fills in the ids. A citation of a note it was not shown is
dropped, and so is a mode no trace supports; both are counted in the output.

Posting under a name already in use makes the next version of that list. A frozen version stays as
it is, and stays the one `tag` uses, until the new one is frozen.

## Tagging traces

`tag` uses the project's newest frozen list, or the one `--taxonomy` names. It refuses a draft,
whose definitions can still change under the count.

Each trace gets one of three answers:

- **modes**: one or more keys of the list, each with a 0..1 score and the span that shows it. The
  score orders traces within a mode; it is not a probability.
- **none fit** (`none_fit`): it failed, and no mode on the list names how. A rising count is the sign
  that a new version is due.
- **no failure**.

A key that is not on the list is dropped and counted. If a trace's only keys were unknown, it is
stored as none fit: the model saw a failure. An answer that cannot be used gets one repair attempt;
after that the trace is reported as failed and nothing is stored for it. It is never recorded as
clean, and the next run asks again. Eight such traces in a row stop the run.

A trace already tagged with this list is skipped until its content changes. `--limit` (100) is how
many new traces one run may tag; it looks through the newest `10 x --limit` settled traces for them.

The counts `tag` prints are counts of the traces it read, not rates. How common a mode is can only
be estimated from traces chosen at random, which `lt failures summary` does and says so.

## Stopping, resuming, and cost

Every usable answer is written to `.lighttrack/failures/` the moment it arrives, under the directory
the runner was started in. After Ctrl-C, a reached `--max-cost`, or an API that would not store the
result, run the same command again from the same directory: finished answers are read from there and
not paid for twice. An unfinished `propose` also goes on with the traces it had chosen. Delete the
file to start over.

Those files quote production traffic. The directory carries its own `.gitignore`, so they are not
committed.

- `--plan` prints how many traces would be asked about and an estimate, and calls no model.
- `--max-cost` refuses a run whose estimate is over it, and stops a running one between calls once
  the real spend reaches it. Up to `--jobs` calls can be in flight at that moment. Calls on a
  subscription seat are listed at list price and do not count, as everywhere else in the runner.
- A model the price book does not know gets no estimate, and the ceiling cannot bind on it unless the
  provider reports the cost itself, as the Claude CLI does.
- `propose` uses the global `--model`, an expensive judge, and benefits from it. `tag` makes one call a
  trace, so it defaults to `haiku` and does not read the global `--model`; its own `--model` changes it.

These calls go to the provider directly, like every judge call, never through `lt-gateway`. Trace
text and anything a model wrote earlier are fenced as untrusted, exactly as a judge's candidate
answer is.

## Without an API

Both commands run on files, with no LightTrack server:

```bash
lt-runner failures propose --project shop --name agent --from-file traces.jsonl --out draft.json
# read draft.json, then set "status" to "frozen"
lt-runner failures tag --project shop --from-file traces.jsonl --taxonomy-file draft.json --out tags.jsonl
```

`traces.jsonl` holds one `{"trace_id": "...", "text": "..."}` object a line. `tags.jsonl` gets one
annotation a line and is appended to: traces it already holds under that list are skipped. Prices
come from the book compiled into the binary. Three things differ from a run against the API:

- the file is read as it is given, so `--random-share` does not apply; when it holds more than
  `--max-traces`, a fixed subset picked by a hash of the trace id is read;
- there are no spans, so tags carry no `evidence_span_id`;
- a text longer than 60,000 characters keeps its start and its end, and says how much was cut.

## Limits worth knowing

- The list is one model's reading. Read it before freezing: `frozen_by` records which key approved
  it, not that anybody agreed with it.
- Tags are not calibrated. Nothing here measures how often the tagging model is right; label a
  sample by hand before acting on a count.
- A trace that stored no input or output has nothing to read. It is counted and skipped, which is
  not the same as nothing having gone wrong.
