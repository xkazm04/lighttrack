//! The review copy of a proposal: the same three lists as Markdown, for a pull-request comment or
//! a person who does not want to read JSON.

use std::fmt::Write as _;

use lighttrack_core::TargetCell;

use super::propose::Proposal;

pub(crate) fn markdown(p: &Proposal) -> String {
    let mut out = String::new();
    let c = &p.stats.counts;
    let _ = writeln!(out, "# Spec proposal: {}\n", p.benchmark.name);
    let _ = writeln!(
        out,
        "Benchmark `{}`, {} case(s) over {} run(s) across {} target(s); generated {}.\n",
        p.benchmark.id,
        p.stats.cases,
        p.runs.len(),
        p.stats.targets.len(),
        p.generated_at
    );
    let _ = writeln!(
        out,
        "| separating | hard | saturated | unclassified | judge check |\n|--:|--:|--:|--:|--:|\n| {} | {} | {} | {} | {} |\n",
        c.separating, c.hard, c.saturated, c.unclassified, c.judge_check
    );
    if !p.stats.excluded.is_empty() {
        let parts: Vec<String> = p
            .stats
            .excluded
            .iter()
            .map(|(k, n)| format!("{n} `{k}`"))
            .collect();
        let _ = writeln!(out, "Runs left out of the fold: {}.\n", parts.join(", "));
    }

    if p.stats.labels_truncated {
        let _ = writeln!(
            out,
            "**Not every label was read.** Only the newest were checked against the judge, so a \
             case below may have a label against it that this proposal did not see.\n"
        );
    }

    let _ = writeln!(out, "## Retire ({})\n", p.retire.len());
    if p.retire.is_empty() {
        let _ = writeln!(out, "Nothing: no case is saturated and unchallenged.\n");
    } else {
        let _ = writeln!(
            out,
            "Every target passed these in every folded run. They cost a call per target per run \
             and separate nothing.\n\n| case | id | passes / judged |\n|--:|---|---|"
        );
        for r in &p.retire {
            let _ = writeln!(
                out,
                "| {} | {} | {} |",
                r.case,
                id(r.id.as_deref()),
                cells(&r.evidence)
            );
        }
        out.push('\n');
    }

    let _ = writeln!(out, "## Keep against the judge ({})\n", p.keep.len());
    if p.keep.is_empty() {
        let _ = writeln!(
            out,
            "Nothing: no saturated case has a label against the judge.\n"
        );
    } else {
        let _ = writeln!(
            out,
            "Saturated too, but a label contradicts the judge's verdict on them. Check the judge \
             before trusting the class.\n\n| case | id | contradicted by |\n|--:|---|---|"
        );
        for k in &p.keep {
            let _ = writeln!(
                out,
                "| {} | {} | {} |",
                k.case,
                id(k.id.as_deref()),
                k.sources.join(", ")
            );
        }
        out.push('\n');
    }

    add(&mut out, p);
    out
}

/// The `add` list. Ids, hashes and counts only, like the file: nothing here is traffic.
fn add(out: &mut String, p: &Proposal) {
    let _ = writeln!(out, "## Add ({})\n", p.add.len());
    let Some(ev) = &p.evidence else {
        let _ = writeln!(
            out,
            "Nothing: this proposal was mined from case statistics only."
        );
        return;
    };
    if p.add.is_empty() {
        let _ = writeln!(out, "Nothing was mined from {}.\n", ev.sources.join(", "));
    } else {
        let _ = writeln!(
            out,
            "{} mined row(s) are {} distinct input(s). Each entry names a recorded event and the \
             sha256 of its input; the text stays on the server.\n\n\
             | id | signal | tier | event | same input | proof |\n|---|---|---|---|--:|---|",
            ev.add.rows, ev.add.inputs
        );
        for e in &p.add {
            let proof = match &e.proof {
                Some(pr) => format!(
                    "served **{}** ({}), reference {} under `{}`",
                    pr.served, pr.served_answers, pr.reference, pr.policy
                ),
                None => "none: a judge-only signal".to_string(),
            };
            let _ = writeln!(
                out,
                "| `{}` | {} | {} | `{}` | {} | {} |",
                e.id,
                e.mined.signal,
                e.tier.map_or("-", |t| t.as_str()),
                e.source.event,
                e.also.len(),
                proof
            );
        }
        out.push('\n');
    }
    if !ev.withheld.is_empty() {
        let _ = writeln!(
            out,
            "**Not proposed ({}).** On these the judge failed an answer the outcome accepted. \
             The served answer passes the case its input would make, so the case would prove \
             nothing about a model; they are evidence about the judge.\n",
            ev.withheld.len()
        );
        for w in &ev.withheld {
            let _ = writeln!(
                out,
                "- `{}` (+{} with the same input)",
                w.event,
                w.also.len()
            );
        }
        out.push('\n');
    }
    if !ev.skipped.is_empty() {
        let parts: Vec<String> = ev
            .skipped
            .iter()
            .map(|(k, n)| format!("{n} `{k}`"))
            .collect();
        let _ = writeln!(out, "Left out: {}.\n", parts.join(", "));
    }
    for n in &ev.notes {
        let _ = writeln!(out, "Note: {n}\n");
    }
}

fn id(id: Option<&str>) -> String {
    id.map_or_else(|| "-".to_string(), |s| format!("`{s}`"))
}

fn cells(cells: &[TargetCell]) -> String {
    let parts: Vec<String> = cells
        .iter()
        .map(|t| format!("{} {}/{}", t.target, t.passes, t.runs))
        .collect();
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mine::propose::{build, tests::seeded};

    #[test]
    fn the_review_copy_names_every_retired_and_kept_case() {
        let md = markdown(&build(
            "triage",
            &seeded(),
            "2026-12-14T00:00:00.000000000Z",
        ));
        assert!(md.starts_with("# Spec proposal: triage\n"), "{md}");
        assert!(md.contains("## Retire (2)"), "{md}");
        assert!(md.contains("| 3 | - | a 1/1, b 1/1 |"), "{md}");
        assert!(md.contains("## Keep against the judge (1)"), "{md}");
        assert!(md.contains("| 5 | - | outcome:github-labels@v1 |"), "{md}");
        assert!(md.contains("1 `instrument_moved`"), "{md}");
        assert!(md.contains("## Add (0)"), "{md}");
    }
}
