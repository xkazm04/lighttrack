# Tool-use evals

This directory holds the suite that proves models pick this server's tools correctly. It is empty
until you install the server and export its catalog:

```text
python scripts/catalog.py                        # writes evals/mcp/tools.json
lt mcp lint evals/mcp/tools.json                  # names, descriptions, schemas, annotations
lt mcp evals init --catalog evals/mcp/tools.json --out evals/mcp --plan mcp/plan.json
```

`evals init` lays out case slots (one per tool, one per confusable pair, negatives and a held-out
share) in `cases.jsonl` and writes `lighttrack.yml`. Write a realistic user request into each slot,
then:

```text
lt mcp evals check evals/mcp/lighttrack.yml       # coverage, schema validity, leak lint
lt-runner spec check --spec evals/mcp/lighttrack.yml  # mutation testing: are the checks sensitive?
lt-runner bench --spec evals/mcp/lighttrack.yml --gate   # in CI: fails a regression, no labels
```

Tune descriptions with `lt-runner try --spec evals/mcp/lighttrack.yml`; it never runs the held-out cases.
See LightTrack's `docs/MCP_BUILDER.md`.

## Lane 2: are the results right?

`lt mcp evals init ... --results` also writes `results.yml`: the same cases, sent to this server's
eval harness (`python -m <package>.eval`), which executes read-only calls and records destructive
ones as intents. Add `result: {"/field": {"eq": ...}}` to an expected call and a reference `answer`
to the case; `lighttrack.yml` ignores both. `answer_correct` is judge-scored, so its regressions are
unverified (exit 4) until the judge is calibrated on that rubric.
