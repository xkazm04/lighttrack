# M32 — Residue: outcomes as ground truth, replay, case mining, the operate key, harness bench

Size XL · track `residue` (contest verdict A/2) · contexts: scoring, judge-calibration,
benchmark-management, dataset-management, mcp-server, api-security · built in ten milestones
(R0–R9), each one commit or a short series · decisions `D-residue-1` … in `docs/DECISIONS.md`

## Problem

Three things an eval tool needs cost a solo builder time they do not have, and each already exists
as a by-product of work somebody did anyway:

1. **Ground truth.** A judge is trusted after 30 hand labels (`crates/core/src/calibration_trust.rs`).
   Lab #1 needed none: kubernetes maintainers had already labelled every issue, and re-read as
   *outcomes* its 144 answers say the judge passes 21 of the 44 answers the maintainers corrected
   (κ 0.572, under the 0.60 bar). Nothing in the product can store "what somebody did with this
   answer", so that agreement number cannot be produced without a labelling sitting.
2. **A test suite.** `lt-runner bench` needs a spec with cases. Recorded traffic is a suite nobody
   wrote: the served answer is already stored, and a candidate model or prompt can be run over the
   same inputs and paired with it. Nothing replays traffic today; dataset import flattens and scrubs
   the input (`crates/store/src/dataset_import.rs`).
3. **An agent that may run evals.** Starting a benchmark over MCP needs the **admin** key
   (`enqueue_benchmark` was `Admin`), so any agent that can run an eval can also rewrite labels,
   baselines and rubrics — the measured thing can edit the measurement.

Two more follow from the same material: a suite goes stale (15 of Lab #1's 36 cases are answered
correctly by every target and separate nothing), and the instructions an agent runs under
(`CLAUDE.md`, skills) change with no test at all.

## Design

Five features, one vocabulary. Names are exact: the host diffs them against two sibling tracks
(`docs/design/M31-calibration-certificate.md`, `M33-mcp-builder.md`).

### R0 — the operate key and the ground-truth flag (Operator Loop, first half)
- `Scope::Operate` / `KeyScope::Operate`. Minted only alone or beside `read`
  (`lighttrack_core::operate_set_is_valid`); any other combination is a 400.
- `Endpoint.ground_truth: bool` on every contract row. A principal **carrying** `operate` is refused
  on every flagged row with 403 `ground_truth` (new `ErrorCode::GroundTruth`), in `access_layer`,
  before the scope check, whatever access the row declares.
- `POST /v1/benchmarks/{id}/enqueue`: `Admin` → `Key(Operate)`. A project key must state
  `max_cost_usd`; the worker takes `min(--max-cost, max_cost_usd)` (`BenchRunPayload.max_cost_usd`).
- `LIGHTTRACK_MCP_ALLOW_WRITES=operate` (`lighttrack_contract::mcp::Writes`): lists and dispatches
  only the mutating tools whose endpoint is `Key(Operate)`.
- Held at build time: contract tests (no `Key(Operate)` row is `ground_truth`; every write on the
  `labels`, `calibrations`, `outcomes` surfaces is) and the derived probe
  `tests_access_matrix::every_ground_truth_row_refuses_an_operate_key`.

### R1–R2 — Outcome Ledger
- `outcomes` table (`Surface::Outcomes`; SQLite and Postgres full, Firestore refused). An outcome is
  an observation: `{ id, project_id, subject: event:<id> | trace:<id>, signal, value?, actor?,
  source, observed_at }`. `tool_call:` subjects are reserved and refused by name.
- `outcome_policies` (versioned, never edited): a rule document `lighttrack-outcome-policy/1` maps
  signals to `pass | fail | ignore | reference` and, for reference signals, compares the answer
  with the reference through `{ answer_ptr, ref_ptr, op: normalized_equal | member_of }`.
- `derive` writes one `Label` per settled event with `labeler = outcome:<policy>@v<n>` and a
  deterministic id, so re-deriving is a replay. The `outcome:` labeler prefix is reserved.
- `label_source` partitions labels before pairing in `calibrations/compute` (default `human`), is
  stored on the calibration record, and `latest_calibration` reads human-sourced rows only. Trust
  responses gain `label_source` and `outcome_trust`; `LIGHTTRACK_OUTCOME_TRUST=report|gate`.

### R3, R6 — Case Miner
- `GET /v1/benchmarks/{id}/case-stats`: a pure fold over run scores into `separating | hard |
  saturated` plus `judge_check`.
- `lt-runner spec propose|apply|explain` (the contract's noun; the report said `suite`): a proposal
  file `lighttrack-spec-proposal/1` that holds ids and hashes only, with a `proof` that the served
  answer fails the proposed case.

### R4–R5 — Replay
- `lt-runner replay`: select eligible events, pin them in a manifest, take the stored output as the
  served arm, run the candidate through `lighttrack-engine`, score both by outcome reference or by
  the rubric judge, report a paired delta with McNemar and gross transitions. Recorded as two
  `BenchmarkRun` rows under a benchmark whose `target` carries the reserved key `replay`.
- Candidate answers are never posted as events.

### R7 — Operator prompts and targeted re-run
- `bench --cases`, enqueue `cases`; MCP prompts `why-red`, `replay-my-change`, `propose-cases`.

### R8–R9 — Harness Bench
- `TargetKind::Agent { harness, config, config_ref }`; a task is a case with `ref` and `env`; the
  patch is scored by the existing `exec` dimension in the sandbox; `not_run` cells for a stopped seat.

## Rules this design inherits
≤ ~300 LOC per file; `main.rs` wiring only; every new `Store` method defaults to
`StoreError::Unsupported` and is implemented on SQLite and Postgres together; fixed-width RFC3339
timestamps; the judge is unbudgeted and never goes through `lt-gateway`; MCP writes stay gated;
generated files (`docs/API.md`, `docs/PARITY.md`, `schema/*/001_init.sql`,
`crates/mcp/tool-contract.json`, `clients/contract/openapi.baseline.json`) are regenerated, never
hand-edited; shared append-only files get one appended block.

## Out of scope (deferred, by name)
The `github-labels` connector; the policy audit against a human sample; multi-turn and tool-call
replay; clustering of proposed cases; pairing by case `id` across spec edits; holdout cases (owned by
the mcp-builder track as case key `holdout`); a second harness; tasks mined from git history.
