//! What `lt demo` prints around the Judge Cards (`card`): the target matrix and where to go next.
//! Plain aligned text — none of `lighttrack-render`'s endpoint renderers has this shape, and its table builder is
//! private to that crate.

use super::aggregate::{TargetAgg, TRIAGE_DIM};
use crate::query::Query;

pub(crate) fn matrix(aggs: &[TargetAgg]) -> String {
    let head = [
        "target",
        "n",
        "pass rate",
        "kind acc",
        "triage_correct judge/maint",
        "p50 ms",
        "$",
    ];
    let rows: Vec<[String; 7]> = aggs
        .iter()
        .map(|a| {
            [
                a.target.clone(),
                a.n.to_string(),
                pct(a.pass_rate),
                pct(a.kind_acc),
                format!(
                    "{} / {:.2}",
                    a.triage_judge.map_or("-".into(), |j| format!("{j:.2}")),
                    a.triage_maint
                ),
                a.p50_ms.map_or("-".into(), |p| p.to_string()),
                cost(a),
            ]
        })
        .collect();
    let mut w: Vec<usize> = head.iter().map(|h| h.chars().count()).collect();
    for r in &rows {
        for (i, c) in r.iter().enumerate() {
            w[i] = w[i].max(c.chars().count());
        }
    }
    let line = |cells: Vec<&str>| {
        let parts: Vec<String> = cells
            .iter()
            .enumerate()
            // The target names its row; every other column is a number and reads right-aligned.
            .map(|(i, c)| match i {
                0 => format!("{c:<width$}", width = w[i]),
                _ => format!("{c:>width$}", width = w[i]),
            })
            .collect();
        format!("  {}\n", parts.join("  ").trim_end())
    };
    let mut out = line(head.to_vec());
    let rule: Vec<String> = w.iter().map(|n| "-".repeat(*n)).collect();
    out.push_str(&line(rule.iter().map(String::as_str).collect()));
    for r in &rows {
        out.push_str(&line(r.iter().map(String::as_str).collect()));
    }
    out
}

fn pct(x: f64) -> String {
    format!("{:.0}%", x * 100.0)
}

/// `$` total, `unpriced` when no case carried a cost, and the unpriced count beside a partial total
/// so a sum over some cases never reads as the price of all of them.
fn cost(a: &TargetAgg) -> String {
    match (a.cost_usd, a.unpriced) {
        (None, _) => "unpriced".into(),
        (Some(c), 0) => format!("{c:.4}"),
        (Some(c), k) => format!("{c:.4} (+{k} unpriced)"),
    }
}

/// A judge whose card was printed, so "Next" can point at it.
pub(crate) struct ShownJudge<'a> {
    pub(crate) label: Option<&'a str>,
    pub(crate) judge: &'a str,
    pub(crate) rubric_id: &'a str,
}

pub(crate) fn next_steps(
    base: &str,
    project: &str,
    run_judge: &str,
    shown: &[ShownJudge],
    bench_id: &str,
) -> String {
    let mut out = format!("Next:\n  View it: {}\n", crate::ui::viewer_url(base));
    // Several judges: the overview follows the benchmark's own, so each compared one gets its page.
    if shown.iter().any(|j| j.label.is_some()) {
        for j in shown {
            let mut q = Query::new("/ui/judge");
            q.push("project", Some(project));
            q.push("benchmark", Some(bench_id));
            q.push("judge", Some(j.judge));
            q.push("rubric_id", Some(j.rubric_id));
            out.push_str(&format!(
                "    judge that {}:\n      {}\n",
                j.label.unwrap_or(j.judge),
                crate::http::url(base, &q.finish())
            ));
        }
    }
    if let Some(j) = shown.first() {
        out.push_str(&format!(
            "  see it     lt --base {base} judges trust {} --project {project} --rubric-id {} --dimension {TRIAGE_DIM}\n",
            j.judge, j.rubric_id
        ));
    }
    out.push_str(&format!(
        "             lt --base {base} events --project {project}   |   MCP (lt-mcp): get_judge_trust, get_benchmark_runs\n  \
         re-judge   lt-runner --base {base} bench --benchmark {bench_id}\n             \
         (live: regenerates every target's answers and judges them with {run_judge} — real model calls, real cost)\n"
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agg(target: &str, cost: Option<f64>, unpriced: usize) -> TargetAgg {
        TargetAgg {
            target: target.into(),
            n: 3,
            mean_overall: 0.7,
            pass_rate: 2.0 / 3.0,
            kind_acc: 1.0,
            triage_judge: Some(0.67),
            triage_maint: 0.5,
            p50_ms: Some(2100),
            p95_ms: Some(2500),
            cost_usd: cost,
            unpriced,
            tokens: 0,
        }
    }

    #[test]
    fn the_matrix_says_unpriced_rather_than_zero() {
        let m = matrix(&[
            agg("claude/opus@low", Some(0.009), 0),
            agg("codex/gpt-5@low", None, 3),
            agg("mixed", Some(0.001), 1),
        ]);
        assert!(m.contains("unpriced") && !m.contains("0.0000"), "{m}");
        assert!(
            m.contains("0.0090") && m.contains("67%") && m.contains("0.67 / 0.50"),
            "{m}"
        );
        assert!(m.contains("0.0010 (+1 unpriced)"), "{m}");
        let widths: Vec<usize> = m.lines().take(2).map(|l| l.chars().count()).collect();
        assert_eq!(widths[0], widths[1], "header and rule align:\n{m}");
    }

    #[test]
    fn next_opens_with_the_viewer_url() {
        let n = next_steps(
            "http://127.0.0.1:8787/",
            "demo-triage",
            "j",
            &[ShownJudge {
                label: None,
                judge: "j",
                rubric_id: "r1",
            }],
            "b1",
        );
        let mut lines = n.lines();
        assert_eq!(lines.next(), Some("Next:"));
        assert_eq!(lines.next(), Some("  View it: http://127.0.0.1:8787/ui/"));
        assert!(n.contains("re-judge   lt-runner"), "{n}");
        assert!(
            !n.contains("/ui/judge"),
            "one judge is the overview's own: {n}"
        );
        let two = [("reads the issue only", "r1"), ("also reads the map", "r2")].map(|(l, r)| {
            ShownJudge {
                label: Some(l),
                judge: "anthropic/m",
                rubric_id: r,
            }
        });
        let n = next_steps("http://127.0.0.1:8787", "demo-triage", "run", &two, "b1");
        for r in ["r1", "r2"] {
            assert!(
                n.contains(&format!("rubric_id={r}")),
                "each judge has its page: {n}"
            );
        }
    }
}
