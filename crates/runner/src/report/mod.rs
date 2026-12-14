//! The gate report (`lighttrack-gate-report/1`) and its Markdown rendering — what a CI step reads
//! and what a pull request is shown.
//!
//! Single-sourced by construction: the decision is the one `gate::decide` made from the runner's
//! status and the API's judge trust; each target line is its posted run report, renamed. Nothing
//! here re-runs a statistic, so the report can restate a verdict but never strengthen one.

pub(crate) mod mcp;
mod md;
mod target;
#[cfg(test)]
mod tests;
pub(crate) mod tools;

use serde_json::{json, Map, Value};

use lighttrack_core::{
    Benchmark, BenchmarkRun, CASES_RUN_KEY, PARTIAL_REASON_CASES, PARTIAL_REASON_KEY,
};

use crate::gate::{GateDecision, JudgeTrust, EXIT_REGRESSED, TRUST_NOT_APPLICABLE};

pub(crate) use md::render as render_md;

pub(crate) const SCHEMA: &str = "lighttrack-gate-report/1";

/// Everything a report is built from.
pub(crate) struct ReportInput<'a> {
    pub(crate) bench: &'a Benchmark,
    pub(crate) project: &'a str,
    pub(crate) spec_digest: Option<&'a str>,
    /// The runner's run-level status (`passed` | `regressed` | `no_baseline` | `partial` | …).
    pub(crate) status: &'a str,
    pub(crate) decision: &'a GateDecision,
    pub(crate) trust: &'a JudgeTrust,
    /// This invocation's runs, one per target.
    pub(crate) runs: &'a [BenchmarkRun],
    /// Every other run of the benchmark — where a paired test found its previous run.
    pub(crate) history: &'a [BenchmarkRun],
    /// Caveats raised before the run (a baseline that was not used, …).
    pub(crate) notes: &'a [String],
}

/// The verdict word for a gate exit code. Only 0 is `passed`.
pub(crate) fn verdict_of_code(code: i32) -> &'static str {
    match code {
        0 => "passed",
        EXIT_REGRESSED => "regressed",
        crate::gate::EXIT_ERROR => "errored",
        _ => "unverified",
    }
}

/// Build the report.
pub(crate) fn build(i: &ReportInput) -> Value {
    let verdict = verdict_of_code(i.decision.code);
    // The gate turned the runner's own verdict into unverified (an unproven judge, an unused
    // baseline): no target line may then read stronger than the decision.
    let downgraded = matches!(i.status, "passed" | "regressed")
        && i.decision.code != crate::gate::gate_exit_code(i.status);
    let partial = matches!(i.status, "partial" | "cancelled" | "aborted")
        || i.runs.iter().any(|r| r.report["partial"] == json!(true));
    let targets: Vec<Value> = i
        .runs
        .iter()
        .map(|r| target::entry(r, i.bench.baseline_score, downgraded))
        .collect();

    let mut r = Map::new();
    r.insert("schema".into(), json!(SCHEMA));
    r.insert(
        "benchmark".into(),
        json!({ "id": i.bench.id, "name": i.bench.name }),
    );
    r.insert("project".into(), json!(i.project));
    if let Some(d) = i.spec_digest {
        r.insert("spec_digest".into(), json!(d));
    }
    r.insert(
        "decision".into(),
        json!({ "code": i.decision.code, "verdict": verdict, "reason": reason(i, verdict, &targets) }),
    );
    r.insert("partial".into(), json!(partial));
    // Track residue (M32): cases the spec named and this server could not supply. Absent at zero.
    let unresolved = unresolved(i);
    if unresolved > 0 {
        r.insert("unresolved".into(), json!(unresolved));
    }
    // Track residue (M32): a targeted re-run says why it is partial and which cases it ran.
    if let Some(ran) = cases_run(i) {
        r.insert(PARTIAL_REASON_KEY.into(), json!(PARTIAL_REASON_CASES));
        r.insert(CASES_RUN_KEY.into(), ran.clone());
    }
    r.insert("targets".into(), json!(targets));
    r.insert("dimensions".into(), json!(dimensions(i)));
    r.insert("caveats".into(), json!(caveats(i)));
    r.insert("judge".into(), judge(i));
    r.insert(
        "lighttrack_version".into(),
        json!(env!("CARGO_PKG_VERSION")),
    );
    Value::Object(r)
}

/// How many of the spec's cases did not run because their event could not be fetched: every
/// target's run of one invocation carries the same count.
fn unresolved(i: &ReportInput) -> u64 {
    i.runs
        .iter()
        .filter_map(|r| r.report["unresolved"].as_u64())
        .max()
        .unwrap_or(0)
}

/// The cases a targeted re-run (`--cases`) ran, when this invocation was one.
fn cases_run<'a>(i: &'a ReportInput) -> Option<&'a Value> {
    i.runs
        .iter()
        .find_map(|r| r.report.get(CASES_RUN_KEY).filter(|v| !v.is_null()))
}

/// One sentence: the gate's own reason when it qualified the outcome, else what the status means.
fn reason(i: &ReportInput, verdict: &str, targets: &[Value]) -> String {
    if let Some(r) = &i.decision.reason {
        return r.clone();
    }
    let unresolved = unresolved(i);
    if unresolved > 0 && verdict == "unverified" {
        return format!(
            "{unresolved} case(s) the spec names by event could not be resolved from this server \
             and did not run; unverified, not passed"
        );
    }
    if let (Some(ran), "unverified", "partial") = (cases_run(i), verdict, i.status) {
        let n = ran.as_array().map_or(0, Vec::len);
        return format!(
            "targeted re-run over {n} chosen case(s): a subset is never a verdict; unverified — \
             run the whole benchmark to gate"
        );
    }
    let named = |v: &str| {
        targets
            .iter()
            .filter(|t| t["verdict"] == json!(v))
            .filter_map(|t| t["target"].as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    match (verdict, i.status) {
        ("passed", _) => "no target regressed against its baseline".into(),
        ("regressed", _) => format!("regressed against its baseline: {}", named("regressed")),
        (_, "no_baseline") => {
            "no baseline to compare against, so nothing was tested; unverified, not passed".into()
        }
        (_, "partial") => {
            "the run is partial (spend ceiling, refused or unavailable targets, or unjudged cases); unverified".into()
        }
        (_, "cancelled") => "the run was cancelled before it finished; unverified".into(),
        (_, "aborted") => "the cost pre-flight refused to start the run; unverified".into(),
        (_, s) => format!("run status '{s}' is not a verdict this gate can pass"),
    }
}

fn dimensions(i: &ReportInput) -> Vec<Value> {
    let current = target::dimension_means(&i.runs.iter().collect::<Vec<_>>());
    let previous: Vec<&BenchmarkRun> = i
        .runs
        .iter()
        .filter_map(|r| target::paired_previous(r, i.history))
        .collect();
    let before = target::dimension_means(&previous);
    current
        .into_iter()
        .map(|(key, mean)| {
            let mut d = json!({ "key": key, "mean": mean });
            if let Some(b) = before.get(&key) {
                d["baseline_mean"] = b.clone();
            }
            d
        })
        .collect()
}

fn caveats(i: &ReportInput) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |c: String| {
        if !c.is_empty() && !out.contains(&c) {
            out.push(c);
        }
    };
    for n in i.notes {
        push(n.clone());
    }
    if let Some(c) = &i.trust.gate_caveat {
        push(c.clone());
    }
    let many = i.runs.len() > 1;
    for run in i.runs {
        let label = run.report["target"].as_str().unwrap_or("?");
        let sig = run.report["significance"]["caveats"].as_array();
        let own = run.report["caveats"].as_array();
        for c in sig
            .into_iter()
            .chain(own)
            .flatten()
            .filter_map(Value::as_str)
        {
            push(if many {
                format!("{label}: {c}")
            } else {
                c.to_string()
            });
        }
    }
    out
}

fn judge(i: &ReportInput) -> Value {
    let trust = i.trust.trust.as_deref().unwrap_or("unknown");
    let trust = match trust {
        "trusted" | "untrusted" | TRUST_NOT_APPLICABLE => trust,
        _ => "unknown",
    };
    let mut j = Map::new();
    if trust != TRUST_NOT_APPLICABLE {
        j.insert("model".into(), json!(i.bench.judge_model));
    }
    j.insert("trust".into(), json!(trust));
    if !i.trust.reasons.is_empty() {
        j.insert("reasons".into(), json!(i.trust.reasons));
    }
    // The interval qualifies a measured judge; an unmeasured or inapplicable one has none.
    if let (Some(iv), "trusted" | "untrusted") = (&i.trust.interval, trust) {
        j.insert("interval".into(), iv.clone());
    }
    // M32: only when the trust was measured against outcome-derived labels, so a report over a
    // human-sourced verdict is byte-for-byte what it was.
    if let Some(src) = i
        .trust
        .label_source
        .as_deref()
        .filter(|s| crate::gate_outcome::is_outcome(Some(s)))
    {
        j.insert("label_source".into(), json!(src));
    }
    Value::Object(j)
}
