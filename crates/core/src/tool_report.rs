//! Each tool's production numbers beside its latest tool-use eval: the join `lt mcp report
//! --benchmark` prints and the viewer's `/ui/tools` renders (D67). A tool can pass its eval and fail
//! in production, or the reverse; one row per tool says which.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;

use crate::{BenchmarkRun, ToolCallStats};

/// The key a negative case (one that expects no call) is grouped under.
pub const NO_CALL: &str = "(no call)";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolEval {
    pub cases: u64,
    pub passed: u64,
    pub pass_rate: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolReportRow {
    pub tool: String,
    /// `None` for a tool only the eval names.
    pub production: Option<ToolCallStats>,
    /// `None` for a tool no case of the run expects first.
    pub eval: Option<ToolEval>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolReport {
    /// The run the eval side was read from.
    pub benchmark_run: Option<String>,
    pub rows: Vec<ToolReportRow>,
}

/// What one row says, without a threshold: both sides perfect, one side failing, or one side absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reading {
    Clean,
    ErrorsInProduction,
    FailsEval,
    FailsBoth,
    NotCalledInProduction,
    NoEvalCase,
    /// The row of cases that expect no call: there is no production side to compare with.
    NegativeCases,
}

impl Reading {
    pub fn label(self) -> &'static str {
        match self {
            Reading::Clean => "clean",
            Reading::ErrorsInProduction => "passes eval, errors in production",
            Reading::FailsEval => "fails eval, clean in production",
            Reading::FailsBoth => "fails both",
            Reading::NotCalledInProduction => "not called in production",
            Reading::NoEvalCase => "no eval case",
            Reading::NegativeCases => "negative cases",
        }
    }
}

impl ToolReportRow {
    pub fn reading(&self) -> Reading {
        if self.tool == NO_CALL {
            return Reading::NegativeCases;
        }
        let called = self.production.as_ref().filter(|p| p.calls > 0);
        match (called, &self.eval) {
            (None, _) => Reading::NotCalledInProduction,
            (Some(_), None) => Reading::NoEvalCase,
            (Some(p), Some(e)) => match (e.passed == e.cases, p.errors == 0) {
                (true, true) => Reading::Clean,
                (true, false) => Reading::ErrorsInProduction,
                (false, true) => Reading::FailsEval,
                (false, false) => Reading::FailsBoth,
            },
        }
    }
}

/// The newest run (by `started_at`, then id) whose report lists cases: a run that recorded none, or
/// has not got that far, does not blank the eval side.
pub fn latest_tool_run(runs: &[BenchmarkRun]) -> Option<&BenchmarkRun> {
    runs.iter()
        .filter(|r| r.report.get("cases").is_some_and(Value::is_array))
        .max_by(|a, b| (a.started_at, &a.id).cmp(&(b.started_at, &b.id)))
}

/// One row per (server, tool) the window saw, each joined by tool name to the run's cases (keyed by
/// their first expected tool), then one row per tool only the run names. Sorted by tool, then server.
pub fn tool_report(stats: &[ToolCallStats], run: Option<&BenchmarkRun>) -> ToolReport {
    let mut evals: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let cases = run
        .and_then(|r| r.report.get("cases"))
        .and_then(Value::as_array);
    for c in cases.into_iter().flatten() {
        let Some(facts) = c.get("tool") else { continue };
        let first = facts
            .get("expected")
            .and_then(|e| e.get(0))
            .and_then(Value::as_str);
        let e = evals
            .entry(first.unwrap_or(NO_CALL).to_string())
            .or_default();
        e.0 += 1;
        e.1 += u64::from(c.get("pass").and_then(Value::as_bool).unwrap_or(false));
    }
    let eval = |tool: &str| {
        evals.get(tool).map(|&(cases, passed)| ToolEval {
            cases,
            passed,
            pass_rate: passed as f64 / cases as f64,
        })
    };
    let mut rows: Vec<ToolReportRow> = stats
        .iter()
        .map(|s| ToolReportRow {
            tool: s.tool.clone(),
            production: Some(s.clone()),
            eval: eval(&s.tool),
        })
        .collect();
    for tool in evals.keys() {
        if !stats.iter().any(|s| &s.tool == tool) {
            rows.push(ToolReportRow {
                tool: tool.clone(),
                production: None,
                eval: eval(tool),
            });
        }
    }
    let server = |r: &ToolReportRow| r.production.as_ref().map(|p| p.server.clone());
    rows.sort_by(|a, b| (&a.tool, server(a)).cmp(&(&b.tool, server(b))));
    ToolReport {
        benchmark_run: run.map(|r| r.id.clone()),
        rows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{Duration, Timestamp};
    use serde_json::json;

    fn run(id: &str, age_min: i64, report: Value) -> BenchmarkRun {
        serde_json::from_value(json!({
            "id": id, "benchmark_id": "b", "report": report,
            "started_at": Timestamp::now() - Duration::minutes(age_min),
        }))
        .unwrap()
    }

    fn stat(tool: &str, calls: u64, errors: u64) -> ToolCallStats {
        serde_json::from_value(json!({
            "server": "pets", "tool": tool, "calls": calls, "errors": errors,
            "error_rate": errors as f64 / calls as f64, "last_seen": Timestamp::now(),
        }))
        .unwrap()
    }

    fn case(pass: bool, expected: &[&str]) -> Value {
        json!({ "pass": pass, "tool": { "expected": expected } })
    }

    #[test]
    fn the_latest_run_is_the_newest_with_cases_whatever_the_list_order() {
        let runs = vec![
            run("starting", 1, json!({ "target": "x" })),
            run("new", 10, json!({ "cases": [] })),
            run("old", 60, json!({ "cases": [] })),
        ];
        assert_eq!(latest_tool_run(&runs).map(|r| r.id.as_str()), Some("new"));
        let reversed: Vec<_> = runs.into_iter().rev().collect();
        assert_eq!(
            latest_tool_run(&reversed).map(|r| r.id.as_str()),
            Some("new")
        );
    }

    #[test]
    fn rows_join_by_tool_and_keep_either_side_alone() {
        let r = run(
            "new",
            1,
            json!({ "cases": [
                case(true, &["find"]), case(false, &["find"]), case(true, &["add"]),
                case(true, &[]), { "pass": true },
            ] }),
        );
        let report = tool_report(&[stat("find", 4, 1), stat("inventory", 2, 0)], Some(&r));
        assert_eq!(report.benchmark_run.as_deref(), Some("new"));
        let by = |t: &str| report.rows.iter().find(|x| x.tool == t).unwrap();
        let find = by("find");
        assert_eq!(
            find.eval.as_ref().map(|e| (e.cases, e.passed)),
            Some((2, 1))
        );
        assert_eq!(find.reading(), Reading::FailsBoth);
        assert_eq!(by("add").reading(), Reading::NotCalledInProduction);
        assert_eq!(by("inventory").reading(), Reading::NoEvalCase);
        assert_eq!(by(NO_CALL).eval.as_ref().map(|e| e.cases), Some(1));
        assert_eq!(by(NO_CALL).reading(), Reading::NegativeCases);
        let tools: Vec<&str> = report.rows.iter().map(|x| x.tool.as_str()).collect();
        assert_eq!(tools, [NO_CALL, "add", "find", "inventory"]);
    }

    #[test]
    fn the_reading_names_the_side_that_fails() {
        let row = |errors: u64, passed: u64| ToolReportRow {
            tool: "t".into(),
            production: Some(stat("t", 5, errors)),
            eval: Some(ToolEval {
                cases: 2,
                passed,
                pass_rate: passed as f64 / 2.0,
            }),
        };
        assert_eq!(row(0, 2).reading(), Reading::Clean);
        assert_eq!(row(1, 2).reading(), Reading::ErrorsInProduction);
        assert_eq!(row(0, 1).reading(), Reading::FailsEval);
        assert_eq!(
            Reading::ErrorsInProduction.label(),
            "passes eval, errors in production"
        );
    }
}
