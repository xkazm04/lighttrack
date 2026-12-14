//! A comparison run's cross-target verdict: the frontier, the recommendation with its caveats, the
//! tier discrimination and the effort curve, stored once per matrix.

use crate::dsl::*;
use crate::types::*;
use Access::*;
use KeyScope::*;

pub(crate) const ENDPOINTS: &[Endpoint] = &[
    Endpoint {
        id: "post_benchmark_matrix",
        method: Method::Post,
        // The runner's report-back door, like `post_benchmark_run`: an agent reads the verdict, it
        // never writes the evidence a recommendation is read from.
        machine: true,
        path: "/v1/benchmarks/{id}/matrices",
        access: Key(Manage),
        mutating: true,
        ground_truth: true,
        params: &[
            pm("id", "benchmark", "benchmark id"),
            b("id", JsonTy::String, "the matrix id the runner minted at the start of the comparison"),
            br("status", JsonTy::String, "the matrix's headline status"),
            b("n_cases", JsonTy::Integer, "cases per target"),
            b("run_ids", JsonTy::Array, "the per-target benchmark run ids this matrix summarizes"),
            br("summary", JsonTy::Object, "the matrix summary, stored verbatim (at most 256 KiB)"),
        ],
        response: TypeRef::Untyped(
            "the stored matrix { id, benchmark_id, project_id, status, n_cases, run_ids, summary, \
             created_at }. benchmark_id and project_id come from the authorized benchmark; a \
             duplicate id is a 409 (append-only).",
        ),
        doc: "Record a finished comparison's matrix-level verdict; append-only.",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "list_benchmark_matrices",
        method: Method::Get,
        path: "/v1/benchmarks/{id}/matrices",
        access: Key(Read),
        params: &[
            pm("id", "benchmark", "benchmark id"),
            qt("limit", JsonTy::Integer, "most matrices to return, newest first (default 20, max 200)"),
        ],
        response: TypeRef::Untyped(
            "[{ id, benchmark_id, project_id, status, n_cases, run_ids, summary, created_at }], \
             newest first.",
        ),
        cli: Some(&["benchmarks", "matrices"]),
        doc: "A benchmark's comparison-matrix verdicts, newest first.",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "get_benchmark_matrix",
        method: Method::Get,
        path: "/v1/benchmarks/{id}/matrices/{matrix_id}",
        access: Key(Read),
        params: &[
            pm("id", "benchmark", "benchmark id"),
            p("matrix_id", "a matrix id, or `latest` for the newest"),
        ],
        response: TypeRef::Untyped(
            "{ id, status, n_cases, run_ids, created_at, summary: { targets, best, frontier, \
             recommendation (with its caveats), tier_discrimination, effort curve, spend and \
             partial/cancelled flags } }. A 404 means no comparison has produced one (single-target \
             and simple runs do not).",
        ),
        mcp: Some(McpTool {
            name: "get_benchmark_matrix",
            description: "The stored cross-target verdict of a comparison run: cost/quality frontier, the cheapest-sufficient recommendation with its caveats, tier discrimination and effort curve. Pass matrix_id `latest` for the newest. Read it before choosing a model; the per-target runs (get_benchmark_runs) carry no cross-target claim.",
            args: &["id", "matrix_id"],
            ..McpTool::DEFAULT
        }),
        cli: Some(&["benchmarks", "matrix"]),
        doc: "One comparison matrix's verdict, by id or `latest`.",
        ..Endpoint::DEFAULT
    },
];
