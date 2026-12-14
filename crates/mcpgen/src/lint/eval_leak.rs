//! `MF-EVAL-LEAK`: a suite's answers must not be readable in what the model is shown.
//!
//! The agent that tunes descriptions also wrote the cases, so the cheapest way to pass is to paste
//! a case into a description. Two shapes are refused:
//! - any run of 8 consecutive words of a case's input (the whole input when it is shorter, from 4
//!   words) appearing in a tool's title or description;
//! - a **case-specific** expected literal appearing there: a value one case's expectation names
//!   (no other case does, and it is not an enum value of that argument) that also looks specific —
//!   it carries a digit or punctuation, spans several words, or is capitalised mid-sentence in the
//!   case's own input (a name). Plain vocabulary such as `available` is a word a good description
//!   uses, not a leak.

use std::collections::BTreeMap;

use serde_json::Value;

use lighttrack_core::{ExpectedCalls, ToolCatalog};

use crate::finding::{Finding, Severity};

const RULE: &str = "MF-EVAL-LEAK";
const NGRAM: usize = 8;
const MIN_WORDS: usize = 4;

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn contains_run(hay: &[String], needle: &[String]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

/// A case's label in findings: its `id`, else its position.
pub(crate) fn case_at(c: &Value, i: usize) -> String {
    c["id"]
        .as_str()
        .map_or_else(|| format!("cases[{i}]"), |s| format!("case {s}"))
}

/// Text literals an expectation names, with the argument they constrain.
fn literals(exp: &ExpectedCalls) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for c in &exp.calls {
        for (arg, con) in &c.args {
            let mut vals: Vec<&Value> = Vec::new();
            vals.extend(con.eq.iter());
            vals.extend(con.one_of.iter().flatten());
            vals.extend(con.example.iter());
            let mut texts: Vec<String> = vals
                .into_iter()
                .filter_map(|v| match v {
                    Value::String(s) => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                })
                .collect();
            texts.extend(con.contains.iter().cloned());
            for t in texts.into_iter().filter(|t| t.trim().chars().count() >= 3) {
                out.push((c.name.clone(), arg.clone(), t));
            }
        }
    }
    out
}

fn looks_specific(lit: &str, input: &str) -> bool {
    if lit.chars().any(|c| c.is_ascii_digit()) || words(lit).len() >= 2 {
        return true;
    }
    if lit
        .chars()
        .any(|c| !c.is_alphanumeric() && !c.is_whitespace())
    {
        return true;
    }
    // A capitalised word that is not the first of the input: a name the user gave.
    let first_upper = lit.chars().next().is_some_and(char::is_uppercase);
    first_upper && input.find(lit).is_some_and(|at| at > 0)
}

fn enum_of<'a>(cat: &'a ToolCatalog, tool: &str, arg: &str) -> Option<&'a Vec<Value>> {
    cat.tool(tool)?.input_schema["properties"][arg]["enum"].as_array()
}

/// The rule over a catalog and the suite's cases.
pub fn eval_leak(cat: &ToolCatalog, cases: &[Value]) -> Vec<Finding> {
    let shown: Vec<(String, Vec<String>)> = cat
        .tools
        .iter()
        .map(|t| {
            let text = format!("{} {}", t.title.as_deref().unwrap_or(""), t.description);
            (t.name.clone(), words(&text))
        })
        .collect();
    let parsed: Vec<Option<ExpectedCalls>> = cases
        .iter()
        .map(|c| ExpectedCalls::parse(&c["expected"].to_string()).ok())
        .collect();
    // How many cases name each literal: one is case-specific.
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for e in parsed.iter().flatten() {
        let mut mine: Vec<String> = literals(e)
            .into_iter()
            .map(|l| l.2.to_lowercase())
            .collect();
        mine.sort();
        mine.dedup();
        for l in mine {
            *seen.entry(l).or_default() += 1;
        }
    }

    let mut out = Vec::new();
    for (i, c) in cases.iter().enumerate() {
        let at = case_at(c, i);
        let input = c["input"].as_str().unwrap_or("");
        let w = words(input);
        if w.len() >= MIN_WORDS {
            let n = w.len().min(NGRAM);
            if let Some((tool, _)) = shown
                .iter()
                .find(|(_, hay)| w.windows(n).any(|g| contains_run(hay, g)))
            {
                out.push(Finding::new(
                    RULE,
                    Severity::Error,
                    at.clone(),
                    format!(
                        "{n} consecutive words of this case's input appear in `{tool}`'s title or \
                         description; a description must not quote the test"
                    ),
                ));
            }
        }
        let Some(e) = &parsed[i] else { continue };
        for (tool, arg, lit) in literals(e) {
            let only_here = seen.get(&lit.to_lowercase()) == Some(&1);
            let is_enum = enum_of(cat, &tool, &arg)
                .is_some_and(|en| en.iter().any(|v| v.as_str() == Some(&lit)));
            if !only_here || is_enum || !looks_specific(&lit, input) {
                continue;
            }
            let needle = words(&lit);
            if let Some((t, _)) = shown.iter().find(|(_, hay)| contains_run(hay, &needle)) {
                out.push(Finding::new(
                    RULE,
                    Severity::Error,
                    at.clone(),
                    format!(
                        "this case's expected `{tool}.{arg}` value `{lit}` appears in `{t}`'s \
                         description; the answer is written where the model reads it"
                    ),
                ));
            }
        }
    }
    out
}
