# Public evidence cases

A **case** is a public, renewable LLM task that LightTrack measures with its own released tooling, so
claims about the judge and the gate are reproducible by anyone. Each case directory holds:

| file | what it is | who writes it |
|---|---|---|
| `case.json` | the task: source repo, selection rule, taxonomy, input template, and the selected items with their **human ground truth** | `scripts/lab/select_issues.py` |
| `rubric.json` | the rubric every recorded run was judged with | hand-authored |
| `recording.json` | one recorded Lab run: per (item, target) output, usage, latency, cost and the judge's verdict | `scripts/lab/export_recording.py` |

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
