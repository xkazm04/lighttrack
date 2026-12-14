//! The two parts of the replay detail view that are not the verdict (M32): a replay that is still
//! a job, and the other scorer's reading of a cohort both scorers could read.
//!
//! Both exist so a reader is never left to infer: a queued replay prints the job's standing and
//! says there is no verdict yet, and a second reading says in words that it does not decide the
//! status — including which regressions each scorer alone saw.

use serde_json::Value;

use crate::md::{f, opt_s, s, u};
use crate::replays::{arr, pts, transitions};

/// A replay started in queue mode that no worker has recorded yet: there is a job and no block.
pub(crate) fn pending(v: &Value) -> Option<String> {
    let job = v.get("job").filter(|j| j.is_object())?;
    let mut out = format!(
        "**replay** `{}` · {} · queued as job `{}` ({})\n\n",
        s(v, "id"),
        opt_s(v, "name").unwrap_or("all"),
        s(job, "id"),
        s(job, "status"),
    );
    if let Some(p) = opt_s(job, "progress") {
        out.push_str(&format!("{p}\n"));
    }
    if let Some(e) = opt_s(job, "error") {
        out.push_str(&format!("error: {e}\n"));
    }
    out.push_str(
        "_Not recorded: no verdict yet. The report appears here once a worker has run it._\n",
    );
    Some(out)
}

/// The other scorer's reading of the same cohort, printed beside the verdict.
pub(crate) fn also_section(out: &mut String, b: &Value) {
    let Some(a) = b.get("also").filter(|a| a.is_object()) else {
        return;
    };
    out.push_str(&format!("\n**Also scored by {}**", s(a, "scored_by")));
    if let Some(j) = a.get("judge").filter(|j| j.is_object()) {
        out.push_str(&format!(
            " · {} under rubric `{}` · trust: {}",
            s(j, "model"),
            s(j, "rubric_id"),
            opt_s(j, "trust").unwrap_or("not read"),
        ));
    }
    if let Some(p) = opt_s(a, "policy") {
        out.push_str(&format!(" · policy `{p}`"));
    }
    out.push('\n');
    match a.get("paired").filter(|p| p.is_object()) {
        Some(p) => out.push_str(&format!(
            "Δ {} over {} · p {:.4} · {}\n",
            pts(f(p, "delta")),
            u(p, "n"),
            f(p, "p"),
            transitions(a.get("transitions").unwrap_or(&Value::Null)),
        )),
        None => out.push_str("Δ not testable under this scorer.\n"),
    }
    // What each scorer alone saw lost: the regressions one of them passes on both sides.
    let ids = |v: &Value, key: &str| -> Vec<String> {
        arr(v, key)
            .filter_map(|x| x.as_str().or_else(|| x["event_id"].as_str()))
            .map(str::to_string)
            .collect()
    };
    let (theirs, ours) = (
        ids(a, "lost"),
        ids(b.get("flips").unwrap_or(&Value::Null), "lost"),
    );
    let only = |mine: &[String], other: &[String]| -> Vec<String> {
        mine.iter()
            .filter(|i| !other.contains(i))
            .map(|i| format!("`{i}`"))
            .collect()
    };
    for (who, ids) in [
        (s(a, "scored_by"), only(&theirs, &ours)),
        (s(b, "scored_by"), only(&ours, &theirs)),
    ] {
        if !ids.is_empty() {
            out.push_str(&format!(
                "Only the {who} reading lost: {}\n",
                ids.join(", ")
            ));
        }
    }
    out.push_str(&format!(
        "_This reading alone would read: {}. It is shown beside the verdict and does not decide the status._\n",
        s(a, "status")
    ));
}
