# Public evidence cases

A **case** is a public, renewable LLM task that LightTrack measures with its own released tooling, so
claims about the judge and the gate are reproducible by anyone. Each case directory holds:

| file | what it is | who writes it |
|---|---|---|
| `case.json` | the task: source repo, selection rule, taxonomy, input template, and the selected items with their **human ground truth** | `scripts/lab/select_issues.py` |
| `rubric.json` | the benchmark rubric every recorded run was judged with (its `llm` dimension is the primary judge) | hand-authored |
| `judges/*.json` | judge-only rubrics for each judge the recording compares (one `llm` dimension; `context_file`, a path relative to the judge rubric's own directory, names a file whose text becomes the rubric's `context` when it is posted) | hand-authored |
| `sig-map.md` | the SIG ownership map a judge may read as its context | `scripts/lab/sig_map.py` |
| `recording.json` | one recorded Lab run: per (item, target) output, usage, latency, cost and each judge's verdict | `scripts/lab/export_recording.py` |
| `with-reference.json` | the compared judges' scores when their prompt showed the reference `kind` (Lab #2's inflated condition), keyed `item\|target` | `scripts/lab/export_recording.py --blind` |
| `lab1/` | Lab #1's case, rubric and recording as published; tests and docs cite them. Replay with `LIGHTTRACK_DEMO_PACK_DIR=cases/issue-triage/lab1 lt demo` | archived |

`trace-screening/` (Labs #3 and #4) is a different kind of case, recorded agent runs instead of prompts. Its own
[README](trace-screening/README.md) describes its files.

Item **text is never stored here.** Only ids, `updated_at` and labels are: issue text belongs to its
authors, so `lt demo` and the Lab fetch it by id at run time and skip (and count) any item whose
`updated_at` no longer matches.

## `case.json` — schema `lighttrack-case/1`

```jsonc
{
  "schema": "lighttrack-case/1",
  "name": "issue-triage",
  "source": { "kind": "github-issues", "repo": "kubernetes/kubernetes" },
  "selection": { "rule": "<human-readable rule>", "selected_at": "<RFC3339>" },
  "taxonomy": { "kinds": ["bug", "..."], "sigs": ["node", "..."] },
  "input_template": "Title: {title}\n\n{body}",
  "strip_line_pattern": "(?m)^[ \\t]*/[a-z][a-z-]*(?:[ \\t].*)?\\r?$",
  "max_body_chars": 4000,
  "system_prompt": "<identical for every target>",
  "items": [ { "id": "12345", "updated_at": "<RFC3339>", "expected": { "kind": "bug", "sigs": ["node"] } } ]
}
```

**Rendering an input** is one rule, applied identically by `scripts/lab/run_lab.py` and `lt demo`:
remove every match of `strip_line_pattern` from the raw body (prow command lines such as `/kind bug`
or `/sig node`, which would hand the model its answer; a path like `/home/prow/...` inside a stack
trace is kept), THEN cut the body to `max_body_chars` characters, THEN fill `input_template`.

The case's benchmark `expected` string is `expected.kind`. The human label on the `triage_correct`
dimension is `1.0` when the predicted `kind` equals `expected.kind` **and** the predicted `sig` is one of
`expected.sigs`, else `0.0` — labeler `maintainers@<repo>`. These are the kubernetes maintainers'
triage decisions (`/kind`, `/sig` and `triage/accepted`), not ours.

## `recording.json` — schema `lighttrack-case-recording/1`

```jsonc
{
  "schema": "lighttrack-case-recording/1",
  "case": "issue-triage",
  "recorded_at": "<RFC3339>",
  "lighttrack": { "version": "0.0.7", "sha": "<git sha>" },
  "judge": "anthropic/claude-fable-5-2",          // the real judge id, verbatim
  "provenance": "recorded",
  "targets": [ { "id": "claude/opus@low", "provider": "claude", "model": "opus", "effort": "low" } ],
  "results": [ {
    "item": "12345", "target": "claude/opus@low",
    "output": "{\"kind\":\"bug\",\"sig\":\"node\",\"reason\":\"...\"}",
    "latency_ms": 2100,
    "usage": { "input": 812, "output": 64 },
    "cost_usd": 0.0031,                              // OMITTED when unpriced (seat-metered codex) — never 0
    "verdict": { "overall": 1.0, "pass": true,
                 "dimensions": { "kind": 1.0, "wellformed": 1.0, "triage_correct": 1.0 },
                 "judge_cost_usd": 0.004 }            // omitted when unknown
  } ]
}
```

Absent values are **omitted keys**, never `0` or `null`: a missing cost is unpriced, not free.

## `recording.json` — schema `lighttrack-case-recording/2`

Version 2 records **more than one judge over the same answers**, so a reader can see what one change
to the judge (Lab #2: the SIG ownership map as rubric `context`) does to its agreement with the
maintainers. Everything in version 1 keeps its meaning; three things are added:

```jsonc
{
  "schema": "lighttrack-case-recording/2",
  // ... every version-1 key; "judge" and each result's "verdict" are the PRIMARY judge's ...
  "judges": [                                       // the first entry is the primary judge
    { "key": "issue-only", "judge": "anthropic/claude-fable-5-2", "rubric": "judges/issue-only.json",
      "label": "reads the issue only",
      "repeatability": { "repeats": 3, "items": 36, "flipped": 2, "flip_rate": 0.056 } },  // omitted when not measured
    { "key": "sig-map", "judge": "anthropic/claude-fable-5-2", "rubric": "judges/sig-map.json",
      "label": "also reads the SIG ownership map" }
  ],
  "results": [ {
    // ... version-1 keys, "verdict" from the benchmark run (primary judge) ...
    "verdicts": {                                   // every NON-primary judge, keyed by judges[].key
      "sig-map": { "overall": 1.0, "pass": true, "dimensions": { "triage_correct": 1.0 },
                   "judge_cost_usd": 0.004 }        // a judge that failed on this row: key omitted
    }
  } ]
}
```

Two optional fields serve a recording whose compared judges run on a different model from the
benchmark's own (Lab #2: the run judged with Fable, the comparison moved to Opus when that seat ran
out): a judge rubric may carry `"judge": "<provider/model>"`, the model that judged under it (read by
the Lab scripts, never posted as a rubric field), and a `judges[]` entry may set `"judge_card": false`
— that judge's verdicts are still each row's `verdict` and the matrix's pass rates, but it is not one
of the judges compared, so `lt demo` prints no Judge Card for it.

Every judge scores the **same stored answer** with a prompt identical but for what its rubric
changes: the primary judge's verdicts come from the benchmark run, the others from
`lt-runner calibrate --rubric-id` over the same answers, which builds the benchmark's prompt. In Lab #2
the compared judges ran **blind**: that prompt without the reference `kind`, which is half of the human
label; their rubrics say so with `hide_expected: true` (see [docs/LAB.md](../docs/LAB.md)). `lt demo` seeds one score set per judge and shows one Judge Card
each, κ recomputed by your server.

