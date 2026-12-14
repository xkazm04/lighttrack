//! Judge forge: split a judge's labelled pairs by a rule, try candidates on one half, and read
//! the other half once.

use crate::dsl::*;
use crate::types::*;
use Access::*;
use KeyScope::*;

pub(crate) const ENDPOINTS: &[Endpoint] = &[
    Endpoint {
        id: "create_label_split",
        method: Method::Post,
        path: "/v1/label-splits",
        access: Key(Manage),
        mutating: true,
        ground_truth: true,
        cli: Some(&["judges", "forge"]),
        params: &[
            br("rubric_id", JsonTy::String, "the rubric whose labelled verdicts are split"),
            br("judge", JsonTy::String, "the judge as `[provider/]model`; matched under its canonical key"),
            b("project_id", JsonTy::String, "project id (required with an admin key)"),
            b("benchmark_id", JsonTy::String, "only this benchmark's labelled cells"),
        ],
        response: TypeRef::Untyped(
            "{ split, excluded: { no_case, other_benchmark } } with split as GET returns it. \
             `train_stock` is the stock judge on the train half; nothing about the sealed half's \
             agreement is returned. 409 `insufficient_labels` (with both halves' counts) unless \
             each half holds 30 labelled pairs and 10 of each human class.",
        ),
        doc: "Cut a (rubric, judge)'s labelled pairs into a train half and a sealed half by a rule on the case.",
        surface: "judge_forge",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "get_label_split",
        method: Method::Get,
        path: "/v1/label-splits/{id}",
        access: Key(Read),
        cli: Some(&["judges", "forge"]),
        params: &[p("id", "label split id"), q("project", "")],
        response: TypeRef::Untyped(
            "{ split, trials } where split is { id, project_id, rubric_id, judge, benchmark_id?, \
             pairs_digest, train_n, sealed_n, train_cases, sealed_cases, train_stock, \
             unsealed_at?, unsealed_trial_id?, sealed_result?, accepted_rubric_id?, created_at }. \
             `sealed_result` is absent until the one unseal.",
        ),
        doc: "One label split and every trial tried against it.",
        surface: "judge_forge",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "unseal_label_split",
        method: Method::Post,
        path: "/v1/label-splits/{id}/unseal",
        access: Key(Manage),
        mutating: true,
        ground_truth: true,
        cli: Some(&["judges", "forge"]),
        params: &[
            p("id", "label split id"),
            br("trial_id", JsonTy::String, "the train-half trial to read on the sealed half"),
            b("project_id", JsonTy::String, "project id (an admin key may omit it)"),
        ],
        response: TypeRef::Untyped(
            "{ split_id, result: { trial_id, kind, candidate, stock, tuned, difference?, verdict: \
             better|not_better, prior_unseals } } with stock and tuned as { threshold, n, kappa?, \
             kappa_lo?, kappa_hi?, table? } on the sealed half. `better` needs the candidate's \
             kappa to exceed the stock judge's. Once: a second call is a 409 whose body carries \
             the stored `result` beside the error.",
        ),
        doc: "Read a split's sealed half once: the stock judge and one chosen candidate.",
        surface: "judge_forge",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "accept_label_split",
        method: Method::Post,
        path: "/v1/label-splits/{id}/accept",
        // Minting a rubric version is admin on its own route; a second door must not be wider.
        access: Admin,
        mutating: true,
        ground_truth: true,
        cli: Some(&["judges", "forge"]),
        params: &[
            p("id", "label split id"),
            b("project_id", JsonTy::String, "narrow the lookup to one project"),
        ],
        response: TypeRef::Untyped(
            "{ split_id, rubric, supersedes, threshold: { from, to }, trust: unknown }. Mints the \
             next version of the split's rubric at the threshold that was `better` on the sealed \
             half. 409 `not_unsealed`, `not_better` or `already_accepted` otherwise. Writes no \
             calibration: the new version starts unknown.",
        ),
        doc: "Mint the rubric version a better threshold earned on the sealed half.",
        surface: "judge_forge",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "create_judge_trials",
        method: Method::Post,
        path: "/v1/judge-trials",
        access: Key(Manage),
        mutating: true,
        ground_truth: true,
        cli: Some(&["judges", "forge"]),
        params: &[
            br("split_id", JsonTy::String, "the split whose train half the candidates are tried on"),
            b("thresholds", JsonTy::Array, "pass lines to try, each within (0, 1] (default 0.50 to 0.95 in steps of 0.05; at most 50)"),
            b("judge", JsonTy::String, "a candidate judge `[provider/]model[@effort]`; makes this a `judge_model` trial scored from `verdicts` (not with `thresholds`)"),
            b("verdicts", JsonTy::Array, "with `judge`: `[{ score_id, value }]`, the candidate judge's overall value in [0, 1] on every item of GET /v1/label-splits/{id}/items"),
            b("cost_usd", JsonTy::Number, "with `judge`: what its calls cost, as the caller measured it"),
            b("project_id", JsonTy::String, "project id (an admin key may omit it)"),
        ],
        response: TypeRef::Untyped(
            "{ split_id, half: train, rubric_threshold, stock, trials: [{ id, split_id, kind, \
             candidate: { threshold } | { judge, spec }, half, kappa, kappa_lo?, kappa_hi?, n, \
             evidence, cost_usd, created_at }] best first, skipped: [{ threshold | judge, reason \
             }], unsealed }. Thresholds: one stored row per pass line. A judge: one row, plus \
             `stock_on_same` (the stock judge on exactly the items the candidate judged) and \
             `unservable`; 400 unless there is one verdict per item. This API calls no judge \
             either way.",
        ),
        doc: "Try pass thresholds, or a candidate judge's posted verdicts, on a split's train half.",
        surface: "judge_forge",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "list_label_split_items",
        method: Method::Get,
        path: "/v1/label-splits/{id}/items",
        access: Key(Read),
        // Read by `lt-runner judge-forge`, which re-judges the items; nobody browses them.
        machine: true,
        params: &[p("id", "label split id"), q("project", "")],
        response: TypeRef::Untyped(
            "{ split_id, half: train, rubric_id, items: [{ score_id, case_key, input, expected?, \
             candidate }], unservable: { no_candidate, no_case } }. The train half only, and \
             blind: no label, no stock verdict. Sealed-half items are never served.",
        ),
        doc: "A split's train half as a candidate judge may see it: each case and the stored answer.",
        surface: "judge_forge",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "list_judge_trials",
        method: Method::Get,
        path: "/v1/judge-trials",
        access: Key(Read),
        cli: Some(&["judges", "forge"]),
        params: &[qr("split_id", "label split id"), q("project", "")],
        response: TypeRef::Untyped("{ split_id, trials: [JudgeTrial] }, oldest first."),
        doc: "Every trial tried against a split, oldest first.",
        surface: "judge_forge",
        ..Endpoint::DEFAULT
    },
];
