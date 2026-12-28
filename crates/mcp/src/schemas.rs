//! `outputSchema` declarations for the read tools — they formalize the `structuredContent` contract
//! that `tool_rendered` returns: list tools wrap their array under `items`, single-entity tools return
//! the object directly. Schemas are deliberately permissive (`additionalProperties: true`, minimal
//! `required`) so the API gaining a field never trips a strict client. Only tools that actually return
//! `structuredContent` (i.e. have a renderer) declare a schema; the rest return plain text.

use serde_json::{json, Value};

mod failure_modes;
mod tool_calls;

/// The `outputSchema` for a tool's structured result, or `None` if the tool returns text only.
pub(crate) fn output_schema(tool: &str) -> Option<Value> {
    let s = match tool {
        "get_capabilities" => capabilities_resp(),
        "list_projects" => list_of(project()),
        "get_cost_summary" => list_of(cost_row()),
        "get_margin" => margin_resp(),
        "query_events" => list_of(event()),
        "get_event" => event(),
        "list_traces" => list_of(trace_summary()),
        "get_trace" => trace_detail(),
        "list_scores" => list_of(score()),
        "get_limit_status" => limit_status_resp(),
        "list_limits" => list_of(limit_rule()),
        "list_alerts" => alerts_resp(),
        "list_margin_policies" => list_of(margin_policy()),
        "list_prices" => list_of(price_row()),
        "list_price_history" => list_of(price_row()),
        "list_unpriced_models" => unpriced_resp(),
        "list_benchmarks" => list_of(benchmark()),
        "get_benchmark" => benchmark(),
        "get_benchmark_runs" => list_of(benchmark_run()),
        "check_benchmark_gate" => gate_resp(),
        "get_benchmark_corrected" => corrected_resp(),
        "get_usecases" => list_of(usecase_row()),
        "query_rollup" => rollup_resp(),
        "get_forecast" => forecast_resp(),
        "list_jobs" => list_of(job()),
        "get_job" => job(),
        "list_schedules" => list_of(schedule()),
        "list_datasets" => list_of(dataset()),
        "get_dataset" => dataset(),
        "list_dataset_items" => list_of(dataset_item()),
        "list_rubrics" => list_of(rubric()),
        "get_rubric" => rubric(),
        "get_collective_leaderboard" => collective_resp(),
        "get_collective_digest" => collective_digest_resp(),
        "get_collective_contributions" => list_of(contribution()),
        "list_labels" => list_of(label()),
        "list_calibrations" => list_of(calibration()),
        "get_judge_trust" => judge_trust_resp(),
        "enqueue_job" => job(),
        "list_prompts" => list_of(prompt_entry()),
        "get_prompt" => resolved_prompt(),
        "get_prompt_quality" => list_of(prompt_quality_row()),
        "list_tool_calls" => list_of(tool_calls::tool_call()),
        "get_tool_call_stats" => list_of(tool_calls::tool_call_stats()),
        // Track residue (M32): appended as one block.
        "list_outcomes" => outcomes_resp(),
        "get_outcome_coverage" => outcome_coverage_resp(),
        "get_benchmark_case_stats" => case_stats_resp(),
        "list_outcome_policies" => outcome_policies_resp(),
        "list_replays" => replays_resp(),
        "get_replay" => replay_resp(),
        // Failure modes (M34): appended as one block. The two writes answer the list they wrote.
        "list_failure_taxonomies" => failure_modes::taxonomies(),
        "get_failure_taxonomy" | "create_failure_taxonomy" | "freeze_failure_taxonomy" => {
            failure_modes::taxonomy()
        }
        "get_failure_modes" => failure_modes::summary(),
        "list_trace_annotations" => failure_modes::annotations(),
        _ => return None,
    };
    Some(s)
}

/// `tool_rendered` wraps a top-level array under `items`; mirror that here.
fn list_of(item: Value) -> Value {
    json!({
        "type": "object",
        "required": ["items"],
        "properties": { "items": { "type": "array", "items": item } }
    })
}

fn obj(props: Value) -> Value {
    json!({ "type": "object", "additionalProperties": true, "properties": props })
}

/// The store capability manifest. `unsupported` is the half that changes an agent's behaviour: a
/// surface listed there means a 501 from its routes is a permanent gap, not absent data.
fn capabilities_resp() -> Value {
    json!({
        "type": "object",
        "required": ["backend", "surfaces", "unsupported"],
        "additionalProperties": true,
        "properties": {
            "backend": {"type":"string"},
            "surfaces": {"type":"array","items":{"type":"string"}},
            "unsupported": {"type":"array","items":{"type":"string"}},
            "atomic_admission": {"type":"boolean"}
        }
    })
}

fn project() -> Value {
    obj(json!({
        "id": {"type":"string"}, "name": {"type":"string"}, "enabled": {"type":"boolean"},
        "redaction": {"type":"string"}, "created_at": {"type":"string"}
    }))
}

fn margin_resp() -> Value {
    json!({
        "type": "object",
        "additionalProperties": true,
        "properties": {
            "dimension": {"type":"string"}, "since": {"type":"string"}, "until": {"type":"string"},
            "total_revenue_usd": {"type":"number"}, "total_cost_usd": {"type":"number"},
            "total_margin_usd": {"type":"number"},
            "rows": { "type":"array", "items": obj(json!({
                "key": {"type":"string"}, "revenue_usd": {"type":"number"},
                "llm_cost_usd": {"type":"number"}, "gross_margin_usd": {"type":"number"},
                "margin_pct": {"type":["number","null"]}, "calls": {"type":"integer"}
            })) }
        }
    })
}

fn cost_row() -> Value {
    obj(json!({
        "project_id": {"type":"string"}, "provider": {"type":"string"}, "model": {"type":"string"},
        "calls": {"type":"integer"}, "input_tokens": {"type":"integer"},
        "output_tokens": {"type":"integer"}, "cost_usd": {"type":"number"}
    }))
}

fn event() -> Value {
    obj(json!({
        "id": {"type":"string"}, "project_id": {"type":"string"}, "ts": {"type":"string"},
        "provider": {"type":"string"}, "model": {"type":"string"}, "operation": {"type":"string"},
        "usage": {"type":"object"}, "cost_usd": {"type":["number","null"]},
        "latency_ms": {"type":["integer","null"]}, "status": {"type":"string"}
    }))
}

fn trace_summary() -> Value {
    obj(json!({
        "trace_id": {"type":"string"}, "project_id": {"type":"string"},
        "started_at": {"type":"string"}, "ended_at": {"type":"string"},
        "duration_ms": {"type":"integer"}, "spans": {"type":"integer"},
        "cost_usd": {"type":"number"}, "input_tokens": {"type":"integer"},
        "output_tokens": {"type":"integer"}, "total_tokens": {"type":"integer"},
        "errors": {"type":"integer"}, "status": {"type":"string"},
        "models": {"type":"array"}
    }))
}

fn trace_detail() -> Value {
    json!({
        "type": "object",
        "additionalProperties": true,
        "properties": {
            "trace_id": {"type":"string"}, "project_id": {"type":"string"},
            "started_at": {"type":"string"}, "ended_at": {"type":"string"},
            "duration_ms": {"type":"integer"}, "status": {"type":"string"},
            "models": {"type":"array"},
            // Truncation signal: a clipped trace's totals cover `spans_logged` of `spans_total`.
            "spans_total": {"type":"integer"}, "spans_logged": {"type":"integer"},
            "spans_truncated": {"type":"boolean"},
            "totals": obj(json!({
                "spans": {"type":"integer"}, "cost_usd": {"type":"number"},
                "input_tokens": {"type":"integer"}, "output_tokens": {"type":"integer"},
                "total_tokens": {"type":"integer"}, "errors": {"type":"integer"}
            })),
            "spans": {"type":"array"},
            "scores": {"type":"array", "items": score()}
        }
    })
}

/// A human verdict (M11). `subject` is the `kind:id` pair a label is *about* — the field an agent
/// needs to join a label back to the event, dataset item or score it grades.
fn label() -> Value {
    obj(json!({
        "id": {"type":"string"}, "project_id": {"type":"string"},
        "subject": {"type":"string","description":"'<kind>:<id>' with kind one of event, dataset_item, score"},
        "value": {"type":"number"}, "pass": {"type":["boolean","null"]},
        "rubric_id": {"type":["string","null"]}, "labeler": {"type":"string"},
        "note": {"type":["string","null"]}, "created_at": {"type":"string"}
    }))
}

/// One judge-human calibration. `kappa` is the number a drift check reads; `n`, `evidence` (the
/// class balance) and `provenance` are why it may or may not be believed.
fn calibration() -> Value {
    obj(json!({
        "id": {"type":"string"}, "project_id": {"type":"string"},
        "judge": {"type":"string"}, "rubric_id": {"type":["string","null"]},
        "dimension": {"type":["string","null"],"description":"the rubric dimension measured; absent = the overall verdict"},
        "kappa": {"type":"number"}, "n": {"type":"integer"}, "kappa_bar": {"type":"number"},
        "trusted": {"type":"boolean"},
        "provenance": {"type":"string","enum":["client_claimed","server_computed"]},
        "evidence": {"type":["object","null"],"description":"human/judge pass and fail counts, threshold, agreement, bias"},
        "created_at": {"type":"string"}
    }))
}

/// `unknown` is not `untrusted`: a judge nobody has measured has taken no check, not failed one.
/// The verdict is the field an agent branches on, so it is required. (This schema used to describe
/// a `verdict` field the API never sent; it now matches `JudgeTrustVerdict`.)
fn judge_trust_resp() -> Value {
    json!({
        "type": "object",
        "required": ["trust"],
        "additionalProperties": true,
        "properties": {
            "trust": {"type":"string","enum":["trusted","untrusted","unknown"]},
            "reasons": {"type":"array","items":{"type":"string"},
                        "description":"`code: sentence` blockers: kappa_below_bar, insufficient_n, insufficient_class, no_class_counts"},
            "calibration": calibration(),
            "interval": {
                "type": "object",
                "description": "95% interval on the deciding record's kappa, resampled by case. Qualifies the verdict; never changes it",
                "properties": {
                    "lo": {"type":"number"}, "hi": {"type":"number"},
                    "decided": {"type":"string","enum":["trusted","untrusted","undecided"]},
                    "labels_to_decide": {"type":"integer"},
                    "method": {"type":"string"}
                }
            },
            "baseline": {
                "type": "object",
                "description": "the best rule with no model, scored on the same labels. Qualifies the verdict; never changes it. `message` is present unless the judge has beaten the rule",
                "properties": {
                    "rule": {"type":"string"},
                    "kappa": {"type":"number"}, "judge_kappa": {"type":"number"},
                    "lo": {"type":"number"}, "hi": {"type":"number"}, "n": {"type":"integer"},
                    "standing": {"type":"string","enum":["no_better","not_shown","beaten"]},
                    "message": {"type":"string"}
                }
            }
        }
    })
}

fn score() -> Value {
    obj(json!({
        "id": {"type":"string"}, "project_id": {"type":"string"}, "event_id": {"type":["string","null"]},
        "rubric": {"type":"string"}, "value": {"type":"number"}, "max": {"type":"number"},
        "pass": {"type":["boolean","null"]}, "scored_by": {"type":"string"},
        "cost_usd": {"type":["number","null"]}, "created_at": {"type":"string"}
    }))
}

fn limit_status_resp() -> Value {
    json!({
        "type": "object",
        "required": ["statuses"],
        "additionalProperties": true,
        "properties": {
            "project_id": {"type":"string"},
            "throttled": {"type":"boolean"},
            "statuses": { "type":"array", "items": obj(json!({
                "metric": {"type":"string"}, "window": {"type":"string"}, "action": {"type":"string"},
                "current": {"type":"number"}, "threshold": {"type":"number"},
                "breached": {"type":"boolean"}, "ratio": {"type":"number"}
            })) },
            // Best-effort, process-local ledger of ingest attempts the caps turned away (429), with the
            // estimated missed cost per (metric, window[, scope]). Absent when nothing's been rejected.
            "rejected": { "type":"array", "items": obj(json!({
                "metric": {"type":"string"}, "window": {"type":"string"}, "scope": {"type":["object","null"]},
                "count": {"type":"integer"}, "est_missed_cost_usd": {"type":"number"},
                "first_ts": {"type":"string"}, "last_ts": {"type":"string"}
            })) }
        }
    })
}

fn gate_resp() -> Value {
    json!({
        "type": "object",
        "required": ["status"],
        "additionalProperties": true,
        "properties": {
            // `partial`: a run the cost ceiling or an operator cut short - unverified, never green.
            "status": {"type":"string","enum":["pass","regressed","no_baseline","no_runs","partial"]},
            "run_id": {"type":["string","null"]}, "mean": {"type":["number","null"]},
            "baseline": {"type":["number","null"]}, "n": {"type":["integer","null"]}
        }
    })
}

/// A comparison's pass rates restated from human labels. `corrected_rate`, `lo` and `hi` are
/// absent unless `status` is `ok`: a row that could not be corrected carries no number to misread.
fn corrected_resp() -> Value {
    json!({
        "type": "object",
        "required": ["benchmark_id", "matrix_id", "targets"],
        "additionalProperties": true,
        "properties": {
            "benchmark_id": { "type": "string" },
            "matrix_id": { "type": "string" },
            "min_labels": { "type": "integer" },
            "targets": { "type": "array", "items": obj(json!({
                "target": { "type": "string" },
                "run_id": { "type": "string" },
                "n_cells": { "type": "integer" },
                "n_labels": { "type": "integer" },
                "judged_rate": { "type": "number" },
                "corrected_rate": { "type": "number" },
                "lo": { "type": "number" },
                "hi": { "type": "number" },
                "status": { "type": "string",
                            "enum": ["ok", "insufficient_labels", "stratum_unlabelled"] }
            })) },
            "baseline": obj(json!({
                "target": { "type": "string" },
                "paired": { "type": "array", "items": obj(json!({
                    "target": { "type": "string" },
                    "source": { "type": "string" },
                    "n": { "type": "integer" },
                    "status": { "type": "string", "enum": ["ok", "insufficient_pairs"] },
                    "judged_delta": { "type": "number" },
                    "mean_delta": { "type": "number" },
                    "z": { "type": "number" },
                    "p": { "type": "number" }
                })) }
            }))
        }
    })
}

fn usecase_row() -> Value {
    obj(json!({
        "name": {"type":["string","null"]}, "provider": {"type":"string"}, "model": {"type":"string"},
        "calls": {"type":"integer"}, "input_tokens": {"type":"integer"},
        "output_tokens": {"type":"integer"}, "cost_usd": {"type":"number"}
    }))
}

/// The grouped rollup. `keys` aligns positionally with the echoed `group_by`, and `unpriced_calls`
/// is what stops `cost_usd` from reading as a complete number when it is a floor.
fn rollup_resp() -> Value {
    json!({
        "type": "object",
        "additionalProperties": true,
        "required": ["group_by", "rows"],
        "properties": {
            "group_by": {"type":"array","items":{"type":"string"}},
            "time_key": {"type":"string"},
            "rows": {"type":"array","items": obj(json!({
                "keys": {"type":"array","items":{"type":["string","null"]}},
                "calls": {"type":"integer"}, "input_tokens": {"type":"integer"},
                "output_tokens": {"type":"integer"}, "cost_usd": {"type":"number"},
                "unpriced_calls": {"type":"integer"},
                "client_reported_cost_usd": {"type":"number"},
                "errors": {"type":"integer"}
            }))}
        }
    })
}

fn forecast_resp() -> Value {
    json!({
        "type": "object",
        "additionalProperties": true,
        "required": ["spend", "budgets", "margins"],
        "properties": {
            "project_id": {"type":"string"}, "generated_at": {"type":"string"},
            "dimension": {"type":"string"}, "horizon_days": {"type":"integer"},
            "lookback_days": {"type":"integer"},
            "spend": obj(json!({
                "cost_trend": {"type":"object"},
                "projected_daily_cost_usd": {"type":"number"},
                "projected_cost_next_7d_usd": {"type":"number"},
                "projected_cost_next_30d_usd": {"type":"number"}
            })),
            "budgets": { "type":"array", "items": obj(json!({
                "rule_id": {"type":"string"}, "metric": {"type":"string"}, "window": {"type":"string"},
                "threshold": {"type":"number"}, "current": {"type":"number"},
                "projected_daily": {"type":"number"}, "eta_days": {"type":["number","null"]}
            })) },
            "margins": { "type":"array", "items": obj(json!({
                "key": {"type":"string"}, "revenue_per_day": {"type":"number"},
                "cost_per_day": {"type":"number"}, "margin_usd": {"type":"number"},
                "currently_profitable": {"type":"boolean"},
                "eta_unprofitable_days": {"type":["number","null"]}
            })) },
            "alerts": { "type":"array", "items": obj(json!({
                "kind": {"type":"string"}, "severity": {"type":"string"}, "subject": {"type":"string"},
                "eta_days": {"type":"number"}, "message": {"type":"string"}
            })) }
        }
    })
}

fn collective_digest_resp() -> Value {
    json!({
        "type": "object",
        "required": ["entries"],
        "additionalProperties": true,
        "properties": {
            "schema_version": {"type":"integer"}, "contributor_id": {"type":"string"},
            "generated_at": {"type":"string"}, "min_cases": {"type":"integer"},
            "entries": { "type":"array", "items": obj(json!({
                "provider": {"type":"string"}, "model": {"type":"string"}, "task_type": {"type":"string"},
                "quality": {"type":"number"}, "pass_rate": {"type":"number"},
                "avg_cost_usd": {"type":"number"}, "p50_latency_ms": {"type":["integer","null"]},
                "n_runs": {"type":"integer"}, "n_cases": {"type":"integer"}
            })) }
        }
    })
}

/// One contribution-ledger row. The digest **body** is deliberately absent from the shape as well
/// as from the store: `digest_sha256` and the counts are what the ledger knows.
fn contribution() -> Value {
    obj(json!({
        "id": {"type":"string"},
        "hub_url_hash": {"type":"string"},
        "contributor_id_as_acked": {"type":["string","null"]},
        "schema_version": {"type":"integer"},
        "generated_at": {"type":"string"},
        "entries_count": {"type":"integer"},
        "projects_included": {"type":"integer"},
        "projects_excluded": {"type":"integer"},
        "digest_sha256": {"type":"string"},
        "ack": {},
        "status": {"type":"string", "enum": ["sent", "rejected", "failed"]},
        "created_at": {"type":"string"}
    }))
}

/// The alert ledger's page. An envelope, not a bare array, so `next_cursor` travels with the rows —
/// and `delivered` is declared explicitly because an EMPTY delivery list is the single most
/// important thing on this page: it means the alert reached nobody.
fn alerts_resp() -> Value {
    json!({
        "type": "object",
        "additionalProperties": true,
        "required": ["alerts"],
        "properties": {
            "next_cursor": {"type":["string","null"]},
            "alerts": { "type":"array", "items": obj(json!({
                "id": {"type":"string"}, "project_id": {"type":["string","null"]},
                "kind": {"type":"string"}, "dedup_key": {"type":"string"},
                "severity": {"type":"string"}, "payload": {"type":["object","null"]},
                "fired_at": {"type":"string"},
                "delivered": { "type":"array", "items": obj(json!({
                    "channel_id": {"type":"string"}, "ok": {"type":"boolean"},
                    "status": {"type":["string","null"]}, "at": {"type":"string"}
                })) },
                "acked_at": {"type":["string","null"]}, "acked_by": {"type":["string","null"]},
                "resolution": {"type":["object","null"]}
            })) }
        }
    })
}

fn limit_rule() -> Value {
    obj(json!({
        "id": {"type":"string"}, "project_id": {"type":"string"}, "metric": {"type":"string"},
        "window": {"type":"string"}, "threshold": {"type":["number","object"]},
        "action": {"type":"string"}, "enabled": {"type":"boolean"},
        "origin": {"type":["string","null"]}, "expires_at": {"type":["string","null"]}
    }))
}

/// A limit rule's threshold is now a number OR an object (a share of recognized revenue), so the
/// schema says so rather than promising a number the server may not send.
fn margin_policy() -> Value {
    obj(json!({
        "id": {"type":"string"}, "project_id": {"type":"string"},
        "trigger": {"type":["object","string"]}, "action": {"type":["object","string"]},
        "min_cost_usd": {"type":"number"}, "cooldown_secs": {"type":"integer"},
        "expiry_secs": {"type":"integer"}, "enabled": {"type":"boolean"}
    }))
}

fn price_row() -> Value {
    obj(json!({
        "provider": {"type":"string"}, "model": {"type":"string"},
        "input_per_mtok": {"type":"number"}, "output_per_mtok": {"type":"number"},
        "cached_input_per_mtok": {"type":["number","null"]}, "effective_from": {"type":"string"},
        "source_url": {"type":["string","null"]},
        "verified_at": {"type":["string","null"]}, "note": {"type":["string","null"]}
    }))
}

/// `list_unpriced_models` — the ledger, plus how fresh the rates that *did* apply are.
fn unpriced_resp() -> Value {
    obj(json!({
        "since": {"type":"string"},
        "unpriced_calls": {"type":"integer"},
        "notes": {"type":"string"},
        "models": {"type":"array","items": obj(json!({
            "provider": {"type":"string"}, "model": {"type":"string"},
            "calls": {"type":"integer"},
            "input_tokens": {"type":"integer"}, "output_tokens": {"type":"integer"},
            "first_seen": {"type":"string"}, "last_seen": {"type":"string"}
        }))},
        "price_book": obj(json!({
            "verified_at": {"type":["string","null"]}, "stale": {"type":"boolean"},
            "stale_after_days": {"type":"integer"}, "rows": {"type":"integer"}
        }))
    }))
}

fn benchmark() -> Value {
    obj(json!({
        "id": {"type":"string"}, "project_id": {"type":"string"}, "name": {"type":"string"},
        "rubric": {"type":"string"}, "rubric_id": {"type":["string","null"]},
        "judge_model": {"type":"string"}, "dataset_ref": {"type":["string","null"]},
        "dataset": {"type":"array"}, "baseline_score": {"type":["number","null"]},
        "created_at": {"type":"string"}
    }))
}

fn benchmark_run() -> Value {
    obj(json!({
        "id": {"type":"string"}, "benchmark_id": {"type":"string"}, "started_at": {"type":"string"},
        "finished_at": {"type":["string","null"]}, "n_cases": {"type":"integer"},
        "mean_score": {"type":["number","null"]}, "pass_rate": {"type":["number","null"]},
        "cost_usd": {"type":"number"}, "status": {"type":"string"},
        "p50_latency_ms": {"type":["integer","null"]}, "p95_latency_ms": {"type":["integer","null"]},
        "total_tokens": {"type":["integer","null"]}
    }))
}

fn job() -> Value {
    obj(json!({
        "id": {"type":"string"}, "type": {"type":"string"}, "status": {"type":"string"},
        "attempts": {"type":"integer"}, "max_attempts": {"type":"integer"},
        "progress": {"type":["string","null"]}, "error": {"type":["string","null"]},
        "result": {}, "created_at": {"type":"string"}, "updated_at": {"type":"string"}
    }))
}

fn schedule() -> Value {
    obj(json!({
        "id": {"type":"string"}, "project_id": {"type":"string"}, "kind": {"type":"string"},
        "payload": {}, "interval_secs": {"type":"integer"}, "next_due": {"type":"string"},
        "last_job_id": {"type":["string","null"]}, "enabled": {"type":"boolean"},
        "created_at": {"type":"string"}
    }))
}

fn dataset() -> Value {
    obj(json!({
        "id": {"type":"string"}, "project_id": {"type":"string"}, "name": {"type":"string"},
        "version": {"type":"integer"}, "frozen": {"type":"boolean"},
        "source": {"type":["string","null"]}, "created_at": {"type":"string"}
    }))
}

fn dataset_item() -> Value {
    obj(json!({
        "id": {"type":"string"}, "dataset_id": {"type":"string"}, "input": {"type":"string"},
        "output": {"type":["string","null"]}, "expected": {"type":["string","null"]},
        "context": {"type":["string","null"]}, "tags": {"type":"array"},
        "source_event_id": {"type":["string","null"]}
    }))
}

fn rubric() -> Value {
    obj(json!({
        "id": {"type":"string"}, "project_id": {"type":"string"}, "name": {"type":"string"},
        "threshold": {"type":"number"}, "created_at": {"type":"string"},
        "dimensions": { "type":"array", "items": obj(json!({
            "key": {"type":"string"}, "description": {"type":"string"}, "weight": {"type":"number"},
            "anchors": {"type":"array"}, "floor": {"type":["number","null"]}
        })) }
    }))
}

fn prompt_entry() -> Value {
    obj(json!({
        "id": {"type":"string"}, "project_id": {"type":"string"}, "name": {"type":"string"},
        "benchmark_id": {"type":["string","null"]},
        "labels": {"type":"object","description":"label → version pointers, e.g. {\"production\": 3}"},
        "created_at": {"type":"string"}, "updated_at": {"type":"string"}
    }))
}

fn resolved_prompt() -> Value {
    obj(json!({
        "name": {"type":"string"}, "version": {"type":"integer"}, "label": {"type":["string","null"]},
        "content": {"type":"string"}, "config": {}, "note": {"type":["string","null"]}
    }))
}

/// One served version'''s quality. `n` and the interval are `required` on purpose: an agent handed a
/// bare mean will compare two versions that are not comparable, and this is the schema that makes
/// the evidence impossible to omit.
fn prompt_quality_row() -> Value {
    json!({
        "type": "object",
        "additionalProperties": true,
        "required": ["tag", "n", "mean", "ci95_low", "ci95_high"],
        "properties": {
            "tag": {"type":["string","null"],"description":"the metadata.prompt tag, null for untagged traffic"},
            "name": {"type":"string"}, "version": {"type":"integer"},
            "n": {"type":"integer","description":"verdicts behind this row — read it before the mean"},
            "mean": {"type":"number","description":"mean of value/max, so rubric scales are comparable"},
            "pass_rate": {"type":"number"},
            "ci95_low": {"type":"number"}, "ci95_high": {"type":"number"},
            "cost_usd": {"type":"number","description":"what the judged events cost"}
        }
    })
}

fn collective_resp() -> Value {
    json!({
        "type": "object",
        "required": ["rows"],
        "additionalProperties": true,
        "properties": {
            "contributors": {"type":"integer"}, "n_models": {"type":"integer"},
            "task_type": {"type":["string","null"]},
            "held_back": {"type":"integer"}, "as_of": {"type":["string","null"]},
            "rows": { "type":"array", "items": collective_row() }
        }
    })
}

/// One merged leaderboard row. The uncertainty apparatus is declared on purpose: `quality` alone is a
/// ranking an agent will act on, and the CI, the source spread, the confidence flag, the single-source
/// share, the judge/rubric mixture and the evidence window are what say whether it should.
///
/// `n_rubrics` is a **count**: a rubric fingerprint is a contributor-chosen high-cardinality hash and
/// is never published per row (see `lighttrack_core::collective::provenance`).
fn collective_row() -> Value {
    obj(json!({
        "provider": {"type":"string"}, "model": {"type":"string"}, "task_type": {"type":"string"},
        "quality": {"type":"number"}, "pass_rate": {"type":"number"},
        "quality_ci95": {"type":["number","null"],"description":"95% CI half-width on quality; absent when too few cases carry a known variance"},
        "source_spread": {"type":["number","null"],"description":"weighted SD across the contributors' means — published even when no CI could be formed"},
        "low_confidence": {"type":"boolean","description":"fewer cases than the display floor: shown, not authoritative"},
        "avg_cost_usd": {"type":"number"}, "p50_latency_ms": {"type":["integer","null"]},
        "p95_latency_ms": {"type":["integer","null"]},
        "judge_providers": {"type":"array","items":{"type":"string"}},
        "mixed_judges": {"type":["integer","null"],"description":"judge families behind the row when more than one — the number is incommensurable across them"},
        "n_rubrics": {"type":["integer","null"],"description":"distinct rubrics behind the row; null = not recorded, never agreement"},
        "mixed_rubrics": {"type":["integer","null"],"description":"set when two or more rubrics scored the row — a stronger incommensurability than mixed_judges"},
        "newest_at": {"type":["string","null"],"description":"day of the newest evidence, RFC3339 — how current the row is"},
        "oldest_at": {"type":["string","null"],"description":"day of the oldest evidence, RFC3339"},
        "max_source_share": {"type":"number","description":"share of the row's weight held by its largest single source; 1.0 = one instance's private eval"},
        "mixed_rigor": {"type":"boolean"},
        "n_contributors": {"type":"integer"}, "n_runs": {"type":"integer"}, "n_cases": {"type":"integer"}
    }))
}

// Track residue (M32): appended as one block.
/// The outcome ledger page. An outcome is a neutral fact (`signal` + `value`) about an event or a
/// trace; no field here says whether it was good — a policy decides that, not the ledger.
fn outcomes_resp() -> Value {
    json!({
        "type": "object",
        "additionalProperties": true,
        "required": ["outcomes"],
        "properties": {
            "next_cursor": {"type":["string","null"]},
            "outcomes": { "type":"array", "items": obj(json!({
                "id": {"type":"string"}, "project_id": {"type":"string"},
                "subject": {"type":"string","description":"'event:<id>' or 'trace:<id>'"},
                "signal": {"type":"string"},
                "value": {"description":"any JSON the signal carries; absent when it carries none"},
                "actor": {"type":["string","null"]},
                "source": {"type":"string","description":"`sdk`, `cli` or `connector:<name>`"},
                "observed_at": {"type":"string"}, "created_at": {"type":"string"}
            })) }
        }
    })
}

/// Outcome coverage under one policy. `settled` is what a derive would decide now and `derived`
/// what the label ledger holds; `hand_labels: 0` beside an `agreement` row means the judge was
/// measured with no label anybody typed.
fn outcome_coverage_resp() -> Value {
    let count = json!({"type":"integer"});
    json!({
        "type": "object",
        "additionalProperties": true,
        "required": ["project_id", "answers", "outcomes", "signals", "hand_labels"],
        "properties": {
            "project_id": {"type":"string"},
            "policies": {"type":"array","items":{"type":"string"}},
            "policy": {"type":["object","null"],"description":"the policy version read under; null when the project has none"},
            "answers": count, "outcomes": count, "hand_labels": count,
            "signals": {"type":"array","items": obj(json!({
                "signal": {"type":"string"}, "count": count,
                "meaning": {"type":["string","null"],"description":"pass | fail | reference | ignore under the policy"}
            }))},
            "settled": count, "pending": count, "no_signal": count, "unusable": count,
            "unresolved": count, "ambiguous": count,
            "derived": obj(json!({"labeler": {"type":"string"}, "labels": count, "pass": count, "fail": count})),
            "agreement": {"type":"array","items": obj(json!({
                "judge": {"type":"string"}, "dimension": {"type":["string","null"]},
                "kappa": {"type":"number"}, "n": count,
                "judge_passes_corrected": {"type":["integer","null"],"description":"of the answers the outcome labels failed, how many the judge passed"},
                "corrected": {"type":["integer","null"]},
                "trust": {"type":"string","description":"trusted | untrusted | unknown, measured against the derived labels"},
                "reasons": {"type":"array","items":{"type":"string"}},
                "label_source": {"type":"string"}
            }))},
            "outcome_trust_mode": {"type":"string","description":"report | gate"},
            "truncated": {"type":"boolean"}
        }
    })
}

/// Per-case pass record over a benchmark's newest comparable runs (M32).
fn case_stats_resp() -> Value {
    let count = json!({"type":"integer"});
    json!({
        "type": "object",
        "additionalProperties": true,
        "required": ["benchmark_id", "runs", "targets", "counts", "cases"],
        "properties": {
            "benchmark_id": {"type":"string"},
            "runs_requested": count,
            "runs": {"type":"array","items": obj(json!({
                "id": {"type":"string"}, "target": {"type":"string"}, "status": {"type":"string"}
            }))},
            "excluded": {"type":"object","description":"runs left out, counted by reason: unfinished | pairwise | instrument_moved | dataset_version | case_count"},
            "label_source": {"type":"string","description":"which labels could raise judge_check: any | human | outcome:<policy>[@v<n>]"},
            "labels_truncated": {"type":"boolean","description":"present and true when only the newest labels were read, so a judge_check may be missing"},
            "targets": {"type":"array","items":{"type":"string"}},
            "counts": obj(json!({
                "separating": count, "hard": count, "saturated": count,
                "unclassified": count, "judge_check": count
            })),
            "cases": {"type":"array","items": obj(json!({
                "case": {"type":"integer","description":"1-based case index"},
                "id": {"type":"string"},
                "class": {"type":["string","null"],"description":"separating | hard | saturated; null when a target never judged the case"},
                "judge_check": {"type":"boolean","description":"a label on the same subject contradicts the judge"},
                "judge_check_sources": {"type":"array","items":{"type":"string"}},
                "unstable": {"type":"boolean","description":"one target both passed and failed it across runs"},
                "targets": {"type":"array","items": obj(json!({
                    "target": {"type":"string"}, "runs": count, "passes": count
                }))},
                "unmeasured": {"type":"array","items":{"type":"string"}}
            }))}
        }
    })
}

/// Every version of a project's outcome policies; `rule` is the `lighttrack-outcome-policy/1`
/// document.
fn outcome_policies_resp() -> Value {
    json!({
        "type": "object",
        "additionalProperties": true,
        "required": ["policies"],
        "properties": {
            "policies": { "type":"array", "items": obj(json!({
                "project_id": {"type":"string"}, "name": {"type":"string"},
                "version": {"type":"integer"}, "created_at": {"type":"string"},
                "rule": obj(json!({
                    "schema": {"type":"string"},
                    "signals": {"type":"object","description":"signal name -> pass | fail | ignore | reference"},
                    "settle_secs": {"type":"integer"},
                    "rubric_id": {"type":["string","null"]}, "dimension": {"type":["string","null"]},
                    "reference": {"type":"array","description":"comparators: { answer_ptr, ref_ptr, op: normalized_equal | member_of }"}
                }))
            })) }
        }
    })
}

/// The gross transition counts a replay reports: one per sampled request, never netted.
fn replay_transitions() -> Value {
    let count = json!({"type":"integer"});
    obj(json!({
        "stable_pass": count, "stable_fail": count,
        "lost": {"type":"integer","description":"passed as served, fails with the candidate"},
        "gained": {"type":"integer","description":"failed as served, passes with the candidate"},
        "void": {"type":"integer","description":"an arm has no verdict; nothing can be said"}
    }))
}

/// Traffic replays, newest first. `id` is the candidate-arm run id.
fn replays_resp() -> Value {
    json!({
        "type": "object",
        "additionalProperties": true,
        "required": ["replays"],
        "properties": {
            "replays": { "type":"array", "items": obj(json!({
                "id": {"type":"string"}, "served_run_id": {"type":["string","null"]},
                "benchmark_id": {"type":"string"}, "name": {"type":["string","null"]},
                "started_at": {"type":"string"}, "finished_at": {"type":["string","null"]},
                "status": {"type":"string","description":"passed | regressed | no_baseline"},
                "n_cases": {"type":"integer"},
                "candidate": {"type":["string","null"]},
                "served_targets": {"type":["object","null"],"description":"provider/model → sampled requests it served"},
                "scored_by": {"type":["string","null"]},
                "delta": {"type":["number","null"],"description":"candidate − served, mean paired difference"},
                "p": {"type":["number","null"]},
                "transitions": replay_transitions(),
                "manifest_sha256": {"type":["string","null"]}
            })) }
        }
    })
}

/// One replay. `served.calls` is 0 by construction; `policy`, `paired.mcnemar_p` and `aa_floor`
/// are null when not measured — never 0.
fn replay_resp() -> Value {
    let count = json!({"type":"integer"});
    let arm = obj(json!({
        "run_id": {"type":"string"}, "mean_score": {"type":["number","null"]},
        "pass_rate": {"type":["number","null"]}, "cost_usd": {"type":["number","null"]}
    }));
    let flip = json!({"type":"array","items": obj(json!({
        "event_id": {"type":"string"},
        "also": {"type":"array","items":{"type":"string"},"description":"other events with the same input that flipped the same way"},
        "input_sha256": {"type":"string"},
        "served_score": {"type":"number"}, "candidate_score": {"type":"number"},
        "served_answer": {"type":"string"}, "candidate_answer": {"type":"string"}
    }))});
    json!({
        "type": "object",
        "additionalProperties": true,
        "required": ["id", "status", "replay"],
        "properties": {
            "id": {"type":"string"}, "benchmark_id": {"type":"string"},
            "project_id": {"type":"string"}, "name": {"type":["string","null"]},
            "started_at": {"type":"string"}, "finished_at": {"type":["string","null"]},
            "status": {"type":"string"}, "n_cases": count,
            "served": {"anyOf":[arm.clone(),{"type":"null"}]}, "candidate": arm,
            "replay": obj(json!({
                "arm": {"type":"string"}, "pair_run": {"type":"string"},
                "window": obj(json!({
                    "since": {"type":"string"}, "until": {"type":["string","null"]},
                    "name": {"type":["string","null"]},
                    "sampled": count, "eligible": count, "of": count,
                    "ineligible": {"type":"object","description":"events that could not be replayed, counted per reason"},
                    "scrubbed": count, "strategy": {"type":"string"}
                })),
                "manifest_sha256": {"type":"string","description":"identity of the pinned cohort: sha256 over the sorted sampled event ids"},
                "manifest": {"type":"array","items":{"type":"string"}},
                "served": obj(json!({ "targets": {"type":"object"}, "calls": count })),
                "candidate": obj(json!({
                    "target": {"type":"string"}, "calls": count,
                    "system_prompt_sha256": {"type":["string","null"]},
                    "cost_usd": {"type":"number"}
                })),
                "scored_by": {"type":"string"},
                "policy": {"type":["string","null"]},
                "judge": {"type":["object","null"],"description":"model, rubric_id, trust, label_source, calls, reused, identical"},
                "paired": {"type":["object","null"],"description":"n, delta (candidate − served), z, p, mcnemar_p; null when fewer than two requests have a verdict on both arms"},
                "transitions": replay_transitions(),
                "flips": obj(json!({ "lost": flip.clone(), "gained": flip })),
                "aa_floor": {"type":["object","null"],"description":"null = not measured"},
                "status": {"type":"string"},
                "claim": {"type":"string"}
            }))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::output_schema;

    #[test]
    fn new_tools_declare_an_output_schema() {
        for t in [
            "check_benchmark_gate",
            "get_usecases",
            "get_forecast",
            "get_collective_digest",
            "get_collective_contributions",
        ] {
            assert!(
                output_schema(t).is_some(),
                "{t} should declare an outputSchema"
            );
        }
    }

    #[test]
    fn prompt_read_tools_declare_output_schemas() {
        assert!(output_schema("list_prompts").unwrap()["properties"]
            .get("items")
            .is_some());
        let resolved = output_schema("get_prompt").unwrap();
        assert!(resolved["properties"].get("content").is_some());
        assert!(resolved["properties"].get("version").is_some());
    }

    #[test]
    fn limit_status_schema_carries_the_rejected_block() {
        let s = output_schema("get_limit_status").expect("schema present");
        let props = &s["properties"];
        assert!(props.get("statuses").is_some());
        assert!(
            props.get("rejected").is_some(),
            "rejected block must be schema'd"
        );
    }

    #[test]
    fn gate_schema_enumerates_every_verdict_the_api_emits() {
        let s = output_schema("check_benchmark_gate").unwrap();
        let variants = s["properties"]["status"]["enum"].as_array().unwrap();
        assert_eq!(variants.len(), 5);
        assert!(
            variants.iter().any(|v| v == "partial"),
            "a cost-halted run is its own verdict"
        );
    }

    #[test]
    fn collective_schema_declares_the_honesty_fields() {
        // An agent handed a bare ranking will pick a model from a thin, one-rubric, year-old row and
        // never know it did. The declared contract is what makes those facts impossible to miss.
        let s = output_schema("get_collective_leaderboard").expect("schema present");
        assert!(s["properties"].get("as_of").is_some(), "board date");
        assert!(s["properties"].get("held_back").is_some());
        let row = &s["properties"]["rows"]["items"]["properties"];
        for f in [
            "quality_ci95",
            "source_spread",
            "low_confidence",
            "max_source_share",
            "mixed_judges",
            "n_rubrics",
            "mixed_rubrics",
            "newest_at",
            "oldest_at",
        ] {
            assert!(row.get(f).is_some(), "{f} must be declared");
        }
        assert!(
            row.get("rubric_fingerprints").is_none(),
            "the row publishes the rubric COUNT, never the fingerprints"
        );
    }
}
