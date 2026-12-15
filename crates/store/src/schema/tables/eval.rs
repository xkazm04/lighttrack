//! Verdicts, rubrics, benchmarks and the eval corpus.

use super::super::model::{Column as C, Index as I, Kind::*, Table};

pub static SCORES: Table = Table::new(
    "scores",
    &[
        C::new("id", Text).pk(),
        C::new("project_id", Text).nn(),
        C::new("event_id", Text),
        C::new("rubric", Text).nn(),
        C::new("value", Real).nn(),
        C::new("max", Real).nn().def("1.0").quoted_pg(),
        C::new("pass", Int),
        C::new("reasoning", Text),
        C::new("detail", Json).added("M9").doc(
            "Structured verdict provenance (core::ScoreDetail) as JSON: per-dimension {value, \
             weight, floor_hit, floor_hits/floor_of, reasoning[]}, agreement, sample accounting, \
             bias/injection flags. NULL for scores posted without it. Bounded by \
             ScoreDetail::capped() at the API boundary.",
        ),
        C::new("run_id", Text).added("M9").doc(
            "The benchmark run that produced this verdict (NULL for online/ad-hoc scores). With \
             `case_index` it makes \"every case result for run X\" a query instead of a \
             created_at guess.",
        ),
        C::new("case_index", Int)
            .added("M9")
            .doc("the 1-based case position within that run"),
        C::new("scored_by", Text).nn(),
        C::new("cost_usd", Real),
        C::new("created_at", Ts).nn(),
        C::new("rubric_id", Text).added("M9").doc(
            "Typed verdict identity. `scores.rubric` is one free-text column carrying six \
             encodings, so nothing downstream could tell a benchmark case from a calibration probe \
             without parsing a string — and the alerting window keyed on that string, which made \
             every compare cell a unique key that never accumulated. The legacy label stays \
             verbatim beside these.",
        ),
        C::new("kind", Text).added("M9"),
    ],
)
.indexes(&[
    I::new("idx_scores_project", "project_id, created_at"),
    I::new("idx_scores_event", "event_id").doc(
        "Probe scores by the event they judged: powers the trace-scores join and the online \
         scorer's unscored-events anti-join. Without it both full-scan `scores`.",
    ),
    I::new("idx_scores_run", "run_id, case_index, created_at")
        .doc("Run-scoped case results, already in the listing's order."),
    I::new("idx_scores_rubric_id", "rubric_id, created_at"),
    I::new("idx_scores_kind", "kind, created_at"),
    I::new("idx_scores_created", "created_at").doc(
        "The quality read joins scores to events by event_id and windows on the VERDICT's \
         created_at; without this the join degrades to a scan of the scores table per window.",
    ),
])
.bq("DATE(created_at)", "project_id, rubric");

pub static BENCHMARKS: Table = Table::new(
    "benchmarks",
    &[
        C::new("id", Text).pk(),
        C::new("project_id", Text).nn(),
        C::new("name", Text).nn(),
        C::new("rubric", Text).nn(),
        C::new("judge_model", Text).nn(),
        C::new("target", Json),
        C::new("dataset_ref", Text),
        C::new("dataset", Json).doc("JSON array of {input, expected?, output?}"),
        C::new("rubric_id", Text).doc("optional structured rubric for per-dimension judging"),
        C::new("baseline_score", Real),
        C::new("created_at", Ts).nn(),
        C::new("use_case", Text).added("use-case-evidence").doc(
            "key of the declared use case this benchmark certifies; a registry join by convention, not a foreign key - an unbenchmarked or unknown use case is a report, never a refusal",
        ),
    ],
)
.indexes(&[I::new("idx_benchmarks_project", "project_id, created_at").doc(
    "`list_benchmarks` is `WHERE project_id = ? ORDER BY created_at DESC` and the table only ever \
     grows; without this every project's listing scans every other project's benchmarks and then \
     sorts them.",
)]);

pub static RUBRICS: Table = Table::new(
    "rubrics",
    &[
        C::new("id", Text).pk(),
        C::new("project_id", Text).nn(),
        C::new("name", Text).nn(),
        C::new("dimensions", Json)
            .nn()
            .doc("JSON array of {key, description, weight, anchors, floor?}"),
        C::new("threshold", Real).nn().def("0.7"),
        C::new("created_at", Ts).nn(),
        C::new("version", Int32).nn().def("1").added("M9").doc(
            "A rubric edit changes what a score *means*, and nothing recorded that one had \
             happened. A new version is a new row linked to the old one, never a mutation of it.",
        ),
        C::new("supersedes", Text).added("M9"),
        C::new("context", Text).added("rubric-context").doc(
            "Domain knowledge the judge reads before each case (an ownership map, a style \
             guide). Part of what a verdict means, so a changed context is a new version. NULL \
             when the rubric carries none.",
        ),
        C::new("hide_expected", Bool).added("hide-expected").doc(
            "Keep the case's expected answer out of the judge's prompt; mechanical checks still \
             read it. Part of what a verdict means, so a changed value is a new version. NULL on \
             every row written before the column, and reads as false.",
        ),
    ],
)
.doc("Weighted, anchored rubrics.")
.indexes(&[I::new("idx_rubrics_project", "project_id, created_at").doc(
    "`list_rubrics` is `WHERE project_id = ? ORDER BY created_at DESC`, and M9 made this table \
     append-only: a rubric edit is a new row, never a mutation. So it grows with every revision \
     rather than staying at one row per rubric, and the listing's scan grows with it.",
)]);

pub static BENCHMARK_RUNS: Table = Table::new(
    "benchmark_runs",
    &[
        C::new("id", Text).pk(),
        C::new("benchmark_id", Text).nn().refs("benchmarks(id)"),
        C::new("started_at", Ts).nn(),
        C::new("finished_at", Ts),
        C::new("n_cases", Int).nn().def("0"),
        C::new("mean_score", Real),
        C::new("pass_rate", Real),
        C::new("cost_usd", Real),
        C::new("status", Text).nn().def("'running'"),
        C::new("p50_latency_ms", Int),
        C::new("p95_latency_ms", Int),
        C::new("total_tokens", Int),
        C::new("report", Json),
    ],
)
.indexes(&[
    I::new("idx_benchmark_runs_bench", "benchmark_id, started_at").doc(
        "Run history for one benchmark, already in the listing's order (`WHERE benchmark_id = ? \
         ORDER BY started_at DESC`). This is the table a scheduled benchmark appends to forever, \
         so it is the one place where \"scan it all\" gets worse every night.",
    ),
]);

pub static DATASETS: Table = Table::new(
    "datasets",
    &[
        C::new("id", Text).pk(),
        C::new("project_id", Text).nn(),
        C::new("name", Text).nn(),
        C::new("version", Int).nn().def("1"),
        C::new("frozen", Int).nn().def("0"),
        C::new("source", Text),
        C::new("created_at", Ts).nn(),
        C::new("parent_id", Text).added("M24").doc(
            "The link that makes `version` mean something: a v2 with no parent is just another row \
             that shares a name. Nullable — a pre-M24 dataset is a v1 with no parent.",
        ),
    ],
)
.doc("Versioned evaluation datasets, built by hand or sampled from real events.")
.indexes(&[I::new("idx_datasets_name_version", "project_id, name, version").doc(
    "The version walk and the fork's \"what is the highest version this name already has\" read.",
)]);

pub static DATASET_ITEMS: Table = Table::new(
    "dataset_items",
    &[
        C::new("id", Text).pk(),
        C::new("dataset_id", Text).nn().refs("datasets(id)"),
        C::new("input", Text).nn(),
        C::new("output", Text),
        C::new("expected", Text),
        C::new("context", Text),
        C::new("tags", Json).doc("JSON array"),
        C::new("source_event_id", Text),
        C::new("anonymization", Json).doc("JSON {method, redactions}"),
        C::new("input_hash", Text).added("M24").doc(
            "The normalised-input fingerprint near-duplicate collapse looks up instead of scanning \
             every stored case's text. Nullable, and dedupe treats NULL as \"no match\".",
        ),
        C::new("difficulty", Text).added("M27").doc(
            "The ordered tier this case was graded at (M27): `easy` | `medium` | `hard`, stored as \
             the wire spelling core::Difficulty serializes. `tags` could group cases and never \
             rank them, so nothing could ask which rungs a target actually clears. NULL is \
             UNGRADED, never \"medium\" — every read keeps the two apart, because imputing a middle \
             rung would file unexamined cases into the tier the routing decision reads closest.",
        ),
    ],
)
.indexes(&[
    I::new("idx_dataset_items_ds", "dataset_id"),
    I::new("idx_dataset_items_hash", "dataset_id, input_hash")
        .doc("Dedupe's lookup: the fingerprints already in the target set."),
]);

pub static LABELS: Table = Table::new(
    "labels",
    &[
        C::new("id", Text).pk(),
        C::new("project_id", Text).nn(),
        C::new("subject_kind", Text)
            .nn()
            .doc("event | dataset_item | score"),
        C::new("subject_id", Text).nn(),
        C::new("rubric_id", Text).doc("NULL = a general quality opinion"),
        C::new("value", Real)
            .nn()
            .doc("0..1, comparable with scores.value/max"),
        C::new("pass", Bool).doc("an explicit human call; NULL = derive from value"),
        C::new("dimensions", Json).doc("JSON array of ScoreDim; read whole, never filtered"),
        C::new("labeler", Text)
            .nn()
            .doc("who said so: what makes a result auditable"),
        C::new("note", Text),
        C::new("created_at", Ts).nn(),
        C::new("session_id", Text)
            .added("label-sprint")
            .doc("the label session this answer belongs to; NULL = written outside any session"),
    ],
)
.doc(
    "What a person said about one subject (M11). The subject is TWO columns rather than one \
     \"kind:id\" string, for the reason M9 split `scores.rubric`: a column carrying several \
     encodings is a column nothing can index or join on.",
)
.indexes(&[
    I::new("idx_labels_subject", "subject_kind, subject_id"),
    I::new("idx_labels_project", "project_id, created_at"),
    I::new("idx_labels_rubric", "rubric_id, created_at"),
    I::new("idx_labels_session", "session_id").doc("A session's own answers, read on every step."),
]);

pub static CALIBRATIONS: Table = Table::new(
    "calibrations",
    &[
        C::new("id", Text).pk(),
        C::new("project_id", Text).nn(),
        C::new("judge", Text).nn().doc("canonical [provider/]model"),
        C::new("rubric_id", Text).doc("NULL = the freeform calibration; matched IS NULL"),
        C::new("dataset_id", Text),
        C::new("dataset_version", Int32),
        C::new("kappa", Real).nn(),
        C::new("pearson", Real).nn(),
        C::new("mae", Real).nn(),
        C::new("rmse", Real).nn(),
        C::new("n", Int32)
            .nn()
            .doc("so trust on 12 cases reads as trust on 12 cases"),
        C::new("kappa_bar", Real).nn().doc(
            "stored beside `kappa` so raising the bar later cannot silently re-verdict what was \
             already measured",
        ),
        C::new("trusted", Bool).nn(),
        C::new("created_at", Ts).nn(),
        C::new("provenance", Text).added("earned-trust").doc(
            "client_claimed | server_computed. NULL (every pre-WP7 row) reads as client_claimed: \
             the server never saw the pairs behind those kappas.",
        ),
        C::new("dimension", Text).added("earned-trust").doc(
            "the rubric dimension measured; NULL = the overall verdict. Matched exactly (IS NULL \
             included) by the trust lookup, so a dimension never answers for the overall verdict",
        ),
        C::new("evidence", Json).added("earned-trust").doc(
            "core::CalibrationEvidence as JSON: human/judge pass and fail counts, threshold, \
             agreement, bias. NULL = class balance never reported, which can never be trusted",
        ),
        C::new("kappa_lo", Real)
            .added("label-sprint")
            .doc("lower bound of the 95% interval on kappa, resampled by case; NULL = no interval"),
        C::new("kappa_hi", Real).added("label-sprint"),
        C::new("session_id", Text)
            .added("label-sprint")
            .doc("the label session this record certifies, when a sprint produced it"),
        // Track residue (M32).
        C::new("label_source", Text).added("residue").doc(
            "which labels the judge was measured against: NULL = labels a person entered, \
             `outcome:<policy>@v<n>` = labels an outcome policy derived. The human trust lookup \
             reads only NULL rows, so an outcome-sourced kappa never answers for a human one",
        ),
    ],
)
.doc("One completed judge↔human calibration (M11). Append-only: a re-measurement is a new row.")
.indexes(&[I::new(
    "idx_calibrations_key",
    "project_id, judge, rubric_id, created_at",
)
.doc("The lookup every gate makes: exactly one (project, judge, rubric) pair, newest first.")]);

pub static BENCHMARK_MATRICES: Table = Table::new(
    "benchmark_matrices",
    &[
        C::new("id", Text).pk(),
        C::new("benchmark_id", Text).nn(),
        C::new("project_id", Text)
            .nn()
            .doc("the benchmark's tenant, stamped by the API; reads are scoped on it"),
        C::new("status", Text)
            .nn()
            .doc("the matrix's headline status, as the printed summary leads with it"),
        C::new("n_cases", Int32).nn(),
        C::new("run_ids", Json)
            .nn()
            .doc("JSON array of the per-target benchmark_runs ids this matrix summarizes"),
        C::new("summary", Json).nn().doc(
            "the runner's matrix summary verbatim: targets, best, frontier, recommendation with \
             its caveats, tier_discrimination, effort curve, spend and partial flags",
        ),
        C::new("created_at", Ts).nn(),
    ],
)
.doc(
    "The cross-target verdict of one comparison run. Append-only. A compare posts one \
     benchmark_runs row per target as each finishes; what only the whole matrix can say lived \
     in the console of whoever ran it.",
)
.indexes(&[I::new(
    "idx_benchmark_matrices_bench",
    "benchmark_id, created_at",
)]);
