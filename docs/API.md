# API surface

<!-- GENERATED FILE — do not edit. Source: `crates/contract/src/endpoints/`.
     Regenerate: `LIGHTTRACK_WRITE_API_MATRIX=1 cargo test -p lighttrack-contract matrix` -->

Every HTTP endpoint this deployment serves, who may call it, and which of the three client
surfaces reaches it. The axum router, the MCP tool catalog, the `lt` verb tree and the
Markdown renderer are all generated from or held to the same table, so this document cannot
describe a route that does not exist, or miss one that does.

| | |
|---|---|
| Endpoints (method × path) | 175 |
| Distinct `/v1` routes | 136 |
| MCP tools | 88 (63 read, 25 write) |
| CLI verbs | 127 |
| Endpoints with a Markdown renderer | 61 |
| Machine doors (SDK / device / provider) | 22 |
| Paged reads | 10 |
| Reachable from neither MCP nor CLI | 0 |

## Endpoints

`Scope` is the capability a **project key** needs; `admin` means no project key reaches it
whatever its scopes, and `—` means the door authenticates something that is not a LightTrack
principal at all. A blank MCP or CLI cell is not an oversight where the row is marked 🔒:
those are machine doors (an SDK's ingest, a device agent's lease, a provider's webhook).

| Method | Path | Scope | MCP tool | CLI | Renderer |
|---|---|---|---|---|---|
| GET | `/health` | — |  | `lt health` |  |
| GET | `/health/live` | — | 🔒 |  |  |
| GET | `/health/ready` | — | 🔒 |  |  |
| GET | `/openapi.json` | — |  | `lt openapi` |  |
| GET | `/v1/capabilities` | `read` | `get_capabilities` | `lt capabilities` | `get_capabilities` |
| POST | `/v1/events` | `ingest` | 🔒 |  |  |
| GET | `/v1/events` | `read` | `query_events` | `lt events` | `query_events` |
| POST | `/v1/events/batch` | `ingest` | 🔒 |  |  |
| GET | `/v1/ingest/status` | admin |  | `lt ingest status` |  |
| GET | `/v1/storage/status` | admin |  | `lt storage status` |  |
| GET | `/v1/events/{id}` | `read` | `get_event` |  | `get_event` |
| POST | `/v1/traces` | `ingest` | 🔒 |  |  |
| GET | `/v1/traces` | `read` | `list_traces` | `lt traces` | `list_traces` |
| GET | `/v1/traces/{id}` | `read` | `get_trace` | `lt trace` | `get_trace` |
| POST | `/v1/traces/{id}/score` | `ingest` | `score_trace` |  |  |
| GET | `/v1/tool-calls` | `read` | `list_tool_calls` | `lt mcp calls` | `list_tool_calls` |
| GET | `/v1/tool-calls/stats` | `read` | `get_tool_call_stats` | `lt mcp report` | `get_tool_call_stats` |
| GET | `/v1/costs` | `read` | `get_cost_summary` | `lt costs` | `get_cost_summary` |
| GET | `/v1/costs/prompts` | `read` |  | `lt costs prompts` |  |
| GET | `/v1/costs/unpriced` | `read` | `list_unpriced_models` | `lt prices unpriced` | `list_unpriced_models` |
| GET | `/v1/quality/prompts` | `read` | `get_prompt_quality` | `lt prompts quality` | `get_prompt_quality` |
| GET | `/v1/usecases` | `read` | `get_usecases` |  | `get_usecases` |
| GET | `/v1/rollup` | `read` | `query_rollup` | `lt rollup` | `query_rollup` |
| GET | `/v1/prices` | `read` | `list_prices` | `lt prices list` | `list_prices` |
| GET | `/v1/prices/history/{provider}/{model}` | `read` | `list_price_history` | `lt prices history` | `list_price_history` |
| PUT | `/v1/prices/{provider}/{model}` | admin | `put_price` |  |  |
| GET | `/v1/forecast` | `read` | `get_forecast` | `lt forecast` | `get_forecast` |
| POST | `/v1/scores` | `ingest` | `record_score` |  |  |
| GET | `/v1/scores` | `read` | `list_scores` |  | `list_scores` |
| GET | `/v1/benchmarks/{id}/regression` | `read` | `get_benchmark_regression` |  |  |
| POST | `/v1/projects/{id}/datasets` | admin | `create_dataset` |  |  |
| GET | `/v1/projects/{id}/datasets` | `read` | `list_datasets` |  | `list_datasets` |
| GET | `/v1/datasets/{id}` | `read` | `get_dataset` |  | `get_dataset` |
| POST | `/v1/datasets/{id}/items` | admin | `add_dataset_item` |  |  |
| GET | `/v1/datasets/{id}/items` | `read` | `list_dataset_items` |  | `list_dataset_items` |
| POST | `/v1/datasets/{id}/freeze` | admin | `freeze_dataset` |  |  |
| POST | `/v1/datasets/{id}/items/from-label` | admin |  | `lt datasets promote` |  |
| GET | `/v1/datasets/{id}/labels` | `read` |  | `lt datasets labels` |  |
| POST | `/v1/datasets/{id}/fork` | admin | `fork_dataset` | `lt datasets fork` |  |
| POST | `/v1/datasets/{id}/items/import` | admin | `import_dataset_items` | `lt datasets import` |  |
| GET | `/v1/projects/{id}/datasets/versions` | `read` |  | `lt datasets versions` |  |
| POST | `/v1/labels` | `manage` | `record_label` | `lt labels add` |  |
| GET | `/v1/labels` | `read` | `list_labels` | `lt labels list` | `list_labels` |
| POST | `/v1/calibrations` | `manage` |  | `lt judges calibrate` |  |
| POST | `/v1/calibrations/compute` | `manage` |  | `lt judges calibrate` |  |
| GET | `/v1/calibrations` | `read` | `list_calibrations` | `lt judges history` | `list_calibrations` |
| GET | `/v1/judges/trust` | `read` | `get_judge_trust` | `lt judges trust` | `get_judge_trust` |
| POST | `/v1/label-sessions` | `manage` |  | `lt labels sprint` |  |
| GET | `/v1/label-sessions` | `read` |  | `lt labels sessions` |  |
| GET | `/v1/label-sessions/{id}` | `read` |  | `lt labels sprint` |  |
| GET | `/v1/label-sessions/{id}/next` | `read` |  | `lt labels sprint` |  |
| POST | `/v1/label-sessions/{id}/finish` | `manage` |  | `lt labels sprint` |  |
| POST | `/v1/label-splits` | `manage` |  | `lt judges forge` |  |
| GET | `/v1/label-splits/{id}` | `read` |  | `lt judges forge` |  |
| POST | `/v1/label-splits/{id}/unseal` | `manage` |  | `lt judges forge` |  |
| POST | `/v1/label-splits/{id}/accept` | admin |  | `lt judges forge` |  |
| POST | `/v1/judge-trials` | `manage` |  | `lt judges forge` |  |
| GET | `/v1/label-splits/{id}/items` | `read` | 🔒 |  |  |
| GET | `/v1/judge-trials` | `read` |  | `lt judges forge` |  |
| POST | `/v1/projects/{id}/rubrics` | admin | `create_rubric` | `lt rubrics create` |  |
| GET | `/v1/projects/{id}/rubrics` | `read` | `list_rubrics` | `lt rubrics list` | `list_rubrics` |
| GET | `/v1/rubrics/{id}` | `read` | `get_rubric` | `lt rubrics show` | `get_rubric` |
| POST | `/v1/rubrics/{id}/versions` | admin |  | `lt rubrics version` |  |
| POST | `/v1/projects/{id}/use-cases` | admin | `upsert_use_case` | `lt use-cases register` |  |
| GET | `/v1/projects/{id}/use-cases` | `read` | `list_use_cases` | `lt use-cases list` |  |
| GET | `/v1/projects/{id}/use-cases/coverage` | `read` | `use_case_coverage` | `lt use-cases coverage` |  |
| GET | `/v1/projects/{id}/use-cases/{key}` | `read` | `get_use_case` | `lt use-cases show` |  |
| GET | `/v1/projects/{id}/use-cases/{key}/benchmarks` | `read` | `use_case_benchmarks` | `lt use-cases benchmarks` |  |
| DELETE | `/v1/projects/{id}/use-cases/{key}` | admin |  | `lt use-cases delete` |  |
| POST | `/v1/projects/{id}/benchmarks` | admin | `create_benchmark` |  |  |
| GET | `/v1/projects/{id}/benchmarks` | `read` | `list_benchmarks` |  | `list_benchmarks` |
| GET | `/v1/benchmarks/{id}` | `read` | `get_benchmark` |  | `get_benchmark` |
| GET | `/v1/benchmarks/{id}/runs` | `read` | `get_benchmark_runs` |  | `get_benchmark_runs` |
| GET | `/v1/benchmarks/{id}/gate` | `read` | `check_benchmark_gate` |  | `check_benchmark_gate` |
| GET | `/v1/benchmarks/{id}/corrected` | `read` | `get_benchmark_corrected` | `lt benchmarks corrected` | `get_benchmark_corrected` |
| POST | `/v1/benchmark-runs` | `manage` | 🔒 |  |  |
| POST | `/v1/benchmarks/{id}/enqueue` | `operate` | `enqueue_benchmark` |  |  |
| GET | `/v1/benchmarks/{id}/case-stats` | `read` | `get_benchmark_case_stats` | `lt benchmarks case-stats` | `get_benchmark_case_stats` |
| POST | `/v1/benchmarks/{id}/matrices` | `manage` | 🔒 |  |  |
| GET | `/v1/benchmarks/{id}/matrices` | `read` |  | `lt benchmarks matrices` |  |
| GET | `/v1/benchmarks/{id}/matrices/{matrix_id}` | `read` | `get_benchmark_matrix` | `lt benchmarks matrix` |  |
| POST | `/v1/projects/{id}/prompts` | admin |  | `lt prompts create` |  |
| GET | `/v1/projects/{id}/prompts` | `read` | `list_prompts` | `lt prompts list` | `list_prompts` |
| GET | `/v1/projects/{id}/prompts/{name}` | `read` | `get_prompt` |  | `get_prompt` |
| PUT | `/v1/projects/{id}/prompts/{name}` | admin |  | `lt prompts link` |  |
| POST | `/v1/projects/{id}/prompts/{name}/versions` | admin | `create_prompt_version` |  |  |
| GET | `/v1/projects/{id}/prompts/{name}/versions` | `read` |  | `lt prompts versions` |  |
| PUT | `/v1/projects/{id}/prompts/{name}/canary` | admin |  | `lt prompts canary` |  |
| POST | `/v1/projects/{id}/prompts/{name}/promote` | admin | `promote_prompt` |  |  |
| GET | `/v1/jobs` | admin | `list_jobs` | `lt jobs list` | `list_jobs` |
| POST | `/v1/jobs` | admin | `enqueue_job` | `lt jobs enqueue` | `get_job` |
| POST | `/v1/jobs/claim` | admin | 🔒 |  |  |
| GET | `/v1/jobs/{id}` | admin | `get_job` | `lt jobs show` | `get_job` |
| POST | `/v1/jobs/{id}/cancel` | admin |  | `lt jobs cancel` |  |
| POST | `/v1/jobs/{id}/progress` | admin | 🔒 |  |  |
| POST | `/v1/jobs/{id}/renew` | admin | 🔒 |  |  |
| POST | `/v1/jobs/{id}/finish` | admin | 🔒 |  |  |
| POST | `/v1/projects/{id}/schedules` | admin | `create_schedule` | `lt schedules create` |  |
| GET | `/v1/projects/{id}/schedules` | `read` |  | `lt schedules list` | `list_schedules` |
| GET | `/v1/schedules` | admin | `list_schedules` | `lt schedules list` | `list_schedules` |
| PUT | `/v1/schedules/{id}` | admin |  | `lt schedules set` |  |
| DELETE | `/v1/schedules/{id}` | admin |  | `lt schedules delete` |  |
| GET | `/v1/schedules/{id}/runs` | admin |  | `lt schedules runs` | `list_jobs` |
| POST | `/v1/projects` | admin | `create_project` | `lt projects create` |  |
| GET | `/v1/projects` | admin | `list_projects` | `lt projects list` | `list_projects` |
| PUT | `/v1/projects/{id}` | admin |  | `lt projects update` |  |
| DELETE | `/v1/projects/{id}` | admin |  | `lt projects archive` |  |
| GET | `/v1/projects/{id}/redaction` | `read` |  | `lt projects redaction` |  |
| POST | `/v1/projects/{id}/keys` | admin |  | `lt keys create` |  |
| GET | `/v1/projects/{id}/keys` | admin |  | `lt keys list` |  |
| DELETE | `/v1/projects/{id}/keys/{kid}` | admin |  | `lt keys revoke` |  |
| POST | `/v1/projects/{id}/keys/{kid}/rotate` | admin |  | `lt keys rotate` |  |
| POST | `/v1/projects/{id}/limits` | admin | `create_limit` | `lt limits set` |  |
| GET | `/v1/projects/{id}/limits` | `read` | `list_limits` | `lt limits list` | `list_limits` |
| PUT | `/v1/limits/{id}` | admin | `update_limit` | `lt limits update` |  |
| DELETE | `/v1/limits/{id}` | admin | `delete_limit` | `lt limits delete` |  |
| POST | `/v1/projects/{id}/margin-policies` | admin |  | `lt margin-policies create` |  |
| GET | `/v1/projects/{id}/margin-policies` | admin | `list_margin_policies` | `lt margin-policies list` | `list_margin_policies` |
| DELETE | `/v1/projects/{id}/margin-policies/{pid}` | admin |  | `lt margin-policies delete` |  |
| GET | `/v1/limits/status` | `read` | `get_limit_status` | `lt limits status` | `get_limit_status` |
| GET | `/v1/limits/usage` | `read` |  | `lt limits usage` |  |
| GET | `/v1/limits/preview` | `read` | `preview_limit` | `lt limits preview` |  |
| POST | `/v1/relay/tasks` | `ingest` |  | `lt relay tasks enqueue` |  |
| GET | `/v1/relay/tasks` | `read` | `list_relay_tasks` | `lt relay tasks list` |  |
| GET | `/v1/relay/tasks/{id}` | `read` | `get_relay_task` |  |  |
| POST | `/v1/relay/tasks/{id}/result` | admin | 🔒 |  |  |
| POST | `/v1/relay/tasks/{id}/renew` | admin | 🔒 |  |  |
| POST | `/v1/relay/tasks/{id}/progress` | admin | 🔒 |  |  |
| POST | `/v1/relay/tasks/{id}/cancel` | `ingest` |  | `lt relay tasks cancel` |  |
| POST | `/v1/relay/lease` | admin | 🔒 |  |  |
| POST | `/v1/relay/devices` | admin |  | `lt relay devices add` |  |
| GET | `/v1/relay/devices` | admin | `list_relay_devices` | `lt relay devices list` |  |
| DELETE | `/v1/relay/devices/{id}` | admin |  | `lt relay devices revoke` |  |
| GET | `/v1/relay/actions` | `read` |  | `lt relay actions` |  |
| POST | `/v1/relay/actions/{action_type}/dataset` | admin |  | `lt relay actions snapshot` |  |
| POST | `/v1/revenue` | admin |  | `lt revenue record` |  |
| POST | `/v1/revenue/reprice` | admin |  | `lt reprice` |  |
| GET | `/v1/margin` | admin | `get_margin` | `lt margin` | `get_margin` |
| GET | `/v1/margin/trend` | admin |  | `lt margin trend` | `get_margin_trend` |
| GET | `/v1/margin/customer/{id}` | admin |  | `lt margin customer` | `get_margin_customer` |
| GET | `/v1/margin/simulate` | admin |  | `lt margin simulate` | `get_margin_simulate` |
| POST | `/v1/billing/{provider}/webhook` | — | 🔒 |  |  |
| GET | `/v1/collective/digest` | admin | `get_collective_digest` | `lt collective digest` | `get_collective_digest` |
| POST | `/v1/collective/ingest` | `ingest` | 🔒 |  |  |
| GET | `/v1/collective/leaderboard` | `read` | `get_collective_leaderboard` | `lt collective leaderboard` | `get_collective_leaderboard` |
| DELETE | `/v1/collective/contribution` | `ingest` |  | `lt collective withdraw` |  |
| POST | `/v1/collective/contribute` | admin |  | `lt collective contribute` |  |
| GET | `/v1/collective/contributions` | admin | `get_collective_contributions` | `lt collective history` | `get_collective_contributions` |
| GET | `/v1/alerts` | `read` | `list_alerts` | `lt alerts list` | `list_alerts` |
| POST | `/v1/alerts/{id}/ack` | `manage` | `ack_alert` | `lt alerts ack` |  |
| POST | `/v1/alerts/{id}/resolution` | admin | 🔒 |  |  |
| GET | `/v1/projects/{id}/alert-channels` | admin |  | `lt alerts channels list` |  |
| PUT | `/v1/projects/{id}/alert-channels` | admin |  | `lt alerts channels set` |  |
| DELETE | `/v1/projects/{id}/alert-channels/{cid}` | admin |  | `lt alerts channels delete` |  |
| POST | `/v1/alert-channels/{id}/test` | admin |  | `lt alerts channels test` |  |
| POST | `/v1/alert-channels/{id}/rotate-secret` | admin |  | `lt alerts channels rotate` |  |
| POST | `/v1/outcomes` | `ingest` |  | `lt outcomes add` |  |
| GET | `/v1/outcomes` | `read` | `list_outcomes` | `lt outcomes list` | `list_outcomes` |
| GET | `/v1/outcomes/coverage` | `read` | `get_outcome_coverage` | `lt outcomes status` | `get_outcome_coverage` |
| PUT | `/v1/projects/{id}/outcome-policies/{name}` | `manage` |  | `lt outcomes policy set` |  |
| GET | `/v1/projects/{id}/outcome-policies` | `read` | `list_outcome_policies` | `lt outcomes policy list` | `list_outcome_policies` |
| POST | `/v1/projects/{id}/outcome-policies/{name}/derive` | `manage` |  | `lt outcomes derive` |  |
| POST | `/v1/replays` | `operate` | `start_replay` |  |  |
| GET | `/v1/replays` | `read` | `list_replays` | `lt replays list` | `list_replays` |
| GET | `/v1/replays/{id}` | `read` | `get_replay` | `lt replays show` | `get_replay` |
| POST | `/v1/failure-taxonomies` | `manage` | `create_failure_taxonomy` |  | `get_failure_taxonomy` |
| GET | `/v1/failure-taxonomies` | `read` | `list_failure_taxonomies` | `lt failures list` | `list_failure_taxonomies` |
| GET | `/v1/failure-taxonomies/{id}` | `read` | `get_failure_taxonomy` | `lt failures show` | `get_failure_taxonomy` |
| PUT | `/v1/failure-taxonomies/{id}` | `manage` |  | `lt failures edit` |  |
| POST | `/v1/failure-taxonomies/{id}/freeze` | `manage` | `freeze_failure_taxonomy` | `lt failures freeze` | `get_failure_taxonomy` |
| POST | `/v1/trace-screens` | `ingest` | 🔒 |  |  |
| GET | `/v1/trace-screens` | `read` | 🔒 |  |  |
| POST | `/v1/trace-annotations` | `ingest` | 🔒 |  |  |
| GET | `/v1/trace-annotations` | `read` | `list_trace_annotations` |  | `list_trace_annotations` |
| GET | `/v1/failure-modes/summary` | `read` | `get_failure_modes` | `lt failures summary` | `get_failure_modes` |

## Replays

A client-keyed write is safe to re-send. An **identical** replay answers `200` with the
record as stored (its `created_at` included — a server-stamped field is never part of
"identical"); a **different** body under a key that is already stored answers `409`
`conflict` and changes nothing. A harness that re-ships a run can therefore resend
everything it sent. Event ingest has its own, older rule: a replayed event id is
acknowledged, never double-counted.

| Method | Path | Keyed by |
|---|---|---|
| POST | `/v1/scores` | `id` (the server mints one when it is omitted) |
| POST | `/v1/labels` | `id`, when the client sends one |
| POST | `/v1/projects/{id}/rubrics` | `name` within the project, against its newest generation; change one through `POST /v1/rubrics/{id}/versions` |
| POST | `/v1/outcomes` | `id`, when the client sends one |
| POST | `/v1/trace-screens` | (project, trace_id, screener, evidence_digest) |
| POST | `/v1/trace-annotations` | (project, trace_id, taxonomy_id, evidence_digest) |

## Ground-truth routes

A call to one of these can change what "correct" means or what was measured: a label, an
outcome, an outcome policy, a calibration, a score, a baseline run, an expected answer, a
rubric. A key that carries the `operate` scope is refused on every one of them with `403`
`ground_truth`, whatever else it carries, so the key an agent holds can start a run and
read it and cannot edit what the run is graded against. The routes an operate key *may*
call are the ones whose scope reads `operate` in the table above.

| Method | Path | Scope |
|---|---|---|
| POST | `/v1/traces/{id}/score` | `ingest` |
| POST | `/v1/scores` | `ingest` |
| POST | `/v1/projects/{id}/datasets` | admin |
| POST | `/v1/datasets/{id}/items` | admin |
| POST | `/v1/datasets/{id}/freeze` | admin |
| POST | `/v1/datasets/{id}/items/from-label` | admin |
| POST | `/v1/datasets/{id}/fork` | admin |
| POST | `/v1/datasets/{id}/items/import` | admin |
| POST | `/v1/labels` | `manage` |
| POST | `/v1/calibrations` | `manage` |
| POST | `/v1/calibrations/compute` | `manage` |
| POST | `/v1/label-sessions` | `manage` |
| POST | `/v1/label-sessions/{id}/finish` | `manage` |
| POST | `/v1/label-splits` | `manage` |
| POST | `/v1/label-splits/{id}/unseal` | `manage` |
| POST | `/v1/label-splits/{id}/accept` | admin |
| POST | `/v1/judge-trials` | `manage` |
| POST | `/v1/projects/{id}/rubrics` | admin |
| POST | `/v1/rubrics/{id}/versions` | admin |
| POST | `/v1/projects/{id}/benchmarks` | admin |
| POST | `/v1/benchmark-runs` | `manage` |
| POST | `/v1/benchmarks/{id}/matrices` | `manage` |
| POST | `/v1/relay/actions/{action_type}/dataset` | admin |
| POST | `/v1/outcomes` | `ingest` |
| PUT | `/v1/projects/{id}/outcome-policies/{name}` | `manage` |
| POST | `/v1/projects/{id}/outcome-policies/{name}/derive` | `manage` |
| POST | `/v1/failure-taxonomies` | `manage` |
| PUT | `/v1/failure-taxonomies/{id}` | `manage` |
| POST | `/v1/failure-taxonomies/{id}/freeze` | `manage` |
| POST | `/v1/trace-screens` | `ingest` |
| POST | `/v1/trace-annotations` | `ingest` |

## Response types

73 of 175 endpoints return a named type that derives `schemars::JsonSchema`, so
`/openapi.json` describes their fields. The other 101 build their body with
`serde_json::json!` and have no struct to point at; the contract describes each in prose and
the generated document carries that prose instead of a field list. Turning one into a named
type is a strict improvement that needs no coordination — add the struct, derive
`JsonSchema`, bind it in `crates/api/src/schema_registry.rs`, and point the row at it.
