//! The human verdict ledger (M11): labels, the judge-human calibration series, and the
//! trust verdict a green benchmark badge should be read against.

use crate::dsl::*;
use crate::types::*;
use Access::*;
use KeyScope::*;

pub(crate) const ENDPOINTS: &[Endpoint] = &[
    Endpoint {
        id: "post_label",
        method: Method::Post,
        path: "/v1/labels",
        access: Key(Manage),
        mutating: true,
        ground_truth: true,
        params: &[
            br("subject", JsonTy::String, "'<kind>:<id>' with kind one of event, dataset_item, score"),
            br("value", JsonTy::Number, "overall quality 0-1, on the same scale a judge verdict normalizes to"),
            br("labeler", JsonTy::String, "who said so — a person, a team"),
            b("project_id", JsonTy::String, "project id (required with an admin key)"),
            b("pass", JsonTy::Boolean, "an explicit human pass/fail; omit to derive it from `value`"),
            b("rubric_id", JsonTy::String, "the rubric this opinion was formed under, if any"),
            b("dimensions", JsonTy::Array, "per-dimension human scores, when the grade was structured"),
            b("note", JsonTy::String, ""),
            b("session_id", JsonTy::String, "the label session this answers; the subject must be a cell of that session's queue (409 otherwise), and an ended session takes no more answers"),
            b("id", JsonTy::String, "your own id for this verdict, so re-sending it replays rather than duplicates (one token, at most 200 bytes); omit and the server mints one"),
        ],
        response: TypeRef::Named("Label"),
        mcp: Some(McpTool {
            name: "record_label",
            description: "Record one human verdict (M11) — the ground truth a judge is calibrated against. `labeler` is required: a verdict with no attribution cannot be audited, which is how a calibration result becomes a number nobody can defend.",
            read_only: false,
            args: &["project_id", "subject", "value", "pass", "rubric_id", "labeler", "note", "id"],
            ..McpTool::DEFAULT
        }),
        cli: Some(&["labels", "add"]),
        doc: "Record one human verdict; `labeler` is required so a calibration stays auditable.",
        replay: Some("`id`, when the client sends one"),
        surface: "labels",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "list_labels",
        method: Method::Get,
        path: "/v1/labels",
        access: Key(Read),
        paged: true,
        params: &[
            q("project", ""),
            q("subject", "'<kind>:<id>' with kind one of event, dataset_item, score"),
            q("rubric_id", ""),
            q("session_id", "only the answers of one label session"),
            qt("limit", JsonTy::Integer, ""),
            q("cursor", "opaque keyset cursor from a previous page"),
        ],
        // `paged`, though the cursor rides in the body rather than `X-Next-Cursor`: `cursor=` is
        // still how the next page is asked for, and that is what a caller has to know.
        response: TypeRef::Untyped(
            "{ labels: [Label], next_cursor } — the cursor rides in the body here, not a header.",
        ),
        mcp: Some(McpTool {
            name: "list_labels",
            description: "Human verdicts (M11): what a person said about an event, a golden-set item, or a judge's own verdict — the ground truth a judge is calibrated against. Narrow with `subject` (`event:<id>` / `dataset_item:<id>` / `score:<id>`) or `rubric_id`.",
            args: &["project", "subject", "rubric_id", "limit", "cursor"],
            ..McpTool::DEFAULT
        }),
        cli: Some(&["labels", "list"]),
        render_kind: Some("list_labels"),
        doc: "The human verdict ledger, newest first.",
        surface: "labels",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "post_calibration",
        method: Method::Post,
        path: "/v1/calibrations",
        access: Key(Manage),
        mutating: true,
        ground_truth: true,
        body: Some(TypeRef::Named("CalibrationRecord")),
        response: TypeRef::Named("CalibrationRecord"),
        cli: Some(&["judges", "calibrate"]),
        doc: "Record a completed judge-human calibration — the row a trust verdict is decided from.",
        surface: "calibrations",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "compute_calibration",
        method: Method::Post,
        path: "/v1/calibrations/compute",
        access: Key(Manage),
        mutating: true,
        ground_truth: true,
        params: &[
            br("judge", JsonTy::String, "the judge as `[provider/]model`; matched and recorded under its canonical `provider/model` key (a bare name is an Anthropic model)"),
            b("project_id", JsonTy::String, "project id (required with an admin key)"),
            b("rubric_id", JsonTy::String, "only verdicts judged under this rubric; also the record's rubric. Omit for the freeform calibration"),
            b("kind", JsonTy::String, "only verdicts of this kind (e.g. `trace`)"),
            b("dimension", JsonTy::String, "measure one rubric dimension on both sides (e.g. `containment`); omit for the overall verdict"),
            b("threshold", JsonTy::Number, "pass threshold both sides are binarized at. The overall verdict of a stored rubric uses that rubric's own threshold: omit it, and a different value is a 400 (`threshold_not_rubric`) unless `dry_run`. Otherwise default 0.7"),
            b("kappa_bar", JsonTy::Number, "kappa bar (default 0.6, never below 0.6)"),
            b("dry_run", JsonTy::Boolean, "compute and answer without recording"),
            b("label_source", JsonTy::String, "which labels to measure against: `human` (default: every label a policy did not derive) or `outcome:<policy>[@v<n>]` (one outcome policy version's derived labels; no version = the newest). Never mixed in one kappa"),
        ],
        response: TypeRef::Untyped(
            "{ recorded, trust, trust_reasons[], low_n?, metrics: { n, kappa|null, degenerate?, \
             pearson, mae, rmse, bias, agreement, human_pass, human_fail, judge_pass, judge_fail, \
             threshold, kappa_bar }, skips: { unlabelled_verdicts, unjudged_labels, \
             superseded_verdicts, verdict_missing_dimension, label_missing_dimension, \
             unanchored_verdicts }, scanned: { verdicts, labels }, truncated, label_source, \
             interval?: { lo, hi, decided, labels_to_decide?, method }, \
             baseline?: { rule, kappa, judge_kappa, lo?, hi?, n, standing, message? }, \
             calibration?: CalibrationRecord } — a server-computed calibration. Labels pair by \
             `event:<id>` or by `score:<id>` (a benchmark cell); `interval` is the 95% interval \
             on kappa, resampled by case. `baseline` is the best rule with no model on the same \
             pairs. `label_source` is `human` or the pinned \
             `outcome:<policy>@v<n>`; `scanned.labels` counts that source only.",
        ),
        cli: Some(&["judges", "calibrate"]),
        doc: "Pair a judge's stored verdicts with stored labels (overall or one dimension), compute the agreement server-side, and record it as `server_computed`.",
        surface: "calibrations",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "list_calibrations",
        method: Method::Get,
        path: "/v1/calibrations",
        access: Key(Read),
        paged: true,
        params: &[
            q("project", ""),
            qt("limit", JsonTy::Integer, ""),
            q("cursor", "opaque keyset cursor from a previous page"),
        ],
        response: TypeRef::Untyped(
            "{ calibrations: [CalibrationRecord], next_cursor } — κ, Pearson, MAE, RMSE and n per \
             measurement, newest first.",
        ),
        mcp: Some(McpTool {
            name: "list_calibrations",
            description: "A project's judge-human calibration history, newest first — the series a drift check reads.",
            args: &["project", "limit", "cursor"],
            ..McpTool::DEFAULT
        }),
        cli: Some(&["judges", "history"]),
        render_kind: Some("list_calibrations"),
        doc: "Judge-human calibration history, newest first.",
        surface: "calibrations",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "get_judge_trust",
        method: Method::Get,
        path: "/v1/judges/trust",
        access: Key(Read),
        params: &[
            q("project", ""),
            qr("judge", "the judge model, e.g. anthropic/claude-haiku-4-5; a bare name is looked up as `anthropic/<name>`"),
            q("rubric_id", "omit for the freeform (rubric-less) judge; a rubric never inherits that trust"),
            q("dimension", "one rubric dimension; omit for the overall verdict. Never inherited either way"),
            q("source", "`human` (default) or `outcome`: answer with the verdict measured against outcome-derived labels instead"),
        ],
        response: TypeRef::Untyped(
            "{ trust: trusted|untrusted|unknown, reasons?: [string], calibration: \
             CalibrationRecord?, interval?: { lo, hi, decided: trusted|untrusted|undecided, \
             labels_to_decide?, method }, baseline?: { rule, kappa, judge_kappa, lo?, hi?, n, \
             standing: no_better|not_shown|beaten, message? }, \
             label_source?: human|outcome:<policy>@v<n>, \
             outcome_trust?: { trust, reasons?, calibration?, label_source } } — `unknown` is \
             'never measured', never 'failed'; `reasons` are `code: sentence` blockers \
             (kappa_below_bar, insufficient_n, insufficient_class, no_class_counts). `interval` \
             qualifies the verdict and never changes it, and so does `baseline`, the best rule \
             with no model on the same labels: its `message` says the judge is no better than the \
             rule, or not yet shown to be. `trust` is measured against labels \
             people entered; `outcome_trust` is the same question against an outcome policy's \
             derived labels, reported beside it and merged into it never.",
        ),
        mcp: Some(McpTool {
            name: "get_judge_trust",
            description: "Whether a judge may be believed for a rubric: `trusted` | `untrusted` | `unknown`, with the calibration record that decided it. `unknown` is NOT `untrusted` — a judge nobody has measured has taken no check, not failed one. Ask this before reading a benchmark gate's green badge as evidence.",
            args: &["project", "judge", "rubric_id", "dimension", "source"],
            ..McpTool::DEFAULT
        }),
        cli: Some(&["judges", "trust"]),
        render_kind: Some("get_judge_trust"),
        doc: "Whether one judge may be believed for one rubric, and the record that decided it.",
        surface: "calibrations",
        ..Endpoint::DEFAULT
    },
];
