//! `lt mcp evals init`: the slots a tool-use suite needs, before anyone writes a request.
//!
//! Per tool, three slots (`direct`, `paraphrase`, `indirect`); per confusable pair (`MF-DESC-02`),
//! one slot that must tell the two apart; per declared workflow, one `multi` slot in exact order;
//! then enough `negative` slots that at least 10% of the suite expects no call. A seeded draw marks
//! at least the holdout share `holdout: true`. Every input, and every value a required argument
//! must carry, is a `TODO` placeholder that `evals check` refuses until the skill has written it.

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use lighttrack_core::ToolCatalog;

use super::check::{HOLDOUT_SHARE, TODO};
use crate::lint::confusable_pairs;

/// What the skeleton is drawn from beyond the catalog.
#[derive(Debug, Clone)]
pub struct SkeletonOptions {
    /// Seeds the holdout draw, so re-running init on one catalog writes one file.
    pub seed: u64,
    /// The share of cases marked `holdout: true` (rounded up).
    pub holdout: f64,
    /// `(name, tools in order)` from the plan's `workflows`, for `multi` slots.
    pub workflows: Vec<(String, Vec<String>)>,
    /// The `tools_file` path the spec names, relative to the spec.
    pub tools_file: String,
}

impl Default for SkeletonOptions {
    fn default() -> Self {
        SkeletonOptions {
            seed: 1,
            holdout: HOLDOUT_SHARE,
            workflows: Vec::new(),
            tools_file: "tools.json".into(),
        }
    }
}

/// The files `evals init` writes: three always, and `results.yml` (lane 2) with `--results`.
#[derive(Debug, Clone)]
pub struct Skeleton {
    pub cases: Vec<Value>,
    pub spec_yaml: String,
    pub readme: String,
    /// Lane 2's spec over the same cases: the server's `/eval` harness as an `http` target.
    pub results_yaml: String,
}

impl Skeleton {
    /// `cases.jsonl` text.
    pub fn cases_jsonl(&self) -> String {
        self.cases.iter().map(|c| c.to_string() + "\n").collect()
    }
}

fn slug(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    out.trim_matches('-').to_string()
}

/// The expected call for `tool`: each required argument pinned to a placeholder the skill replaces
/// with the value its request names.
fn call(cat: &ToolCatalog, tool: &str) -> Value {
    let mut args = Map::new();
    if let Some(t) = cat.tool(tool) {
        for r in t.input_schema["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            args.insert(r.to_string(), json!({ "eq": TODO }));
        }
    }
    if args.is_empty() {
        json!({ "name": tool })
    } else {
        json!({ "name": tool, "args": args })
    }
}

/// Build the skeleton for `cat`.
pub fn init(cat: &ToolCatalog, o: &SkeletonOptions) -> Skeleton {
    let mut slots: Vec<(String, Value)> = Vec::new();
    for t in &cat.tools {
        let n = &t.name;
        for (kind, ask) in [
            ("direct", format!("a user asking, in plain words, for what `{n}` does")),
            ("paraphrase", format!("the same need as the direct slot for `{n}`, phrased another way; do not reuse the description's words")),
            ("indirect", format!("a request where the need for `{n}` is implied, not named")),
        ] {
            slots.push((format!("{TODO}({kind}): {ask}"), json!({ "calls": [call(cat, n)] })));
        }
    }
    for (a, b, _) in confusable_pairs(cat) {
        slots.push((
            format!("{TODO}(confusable): a request for `{a}` that a model could mistake for `{b}`"),
            json!({ "calls": [call(cat, &a)] }),
        ));
    }
    for (name, tools) in o.workflows.iter().filter(|(_, t)| t.len() >= 2) {
        let calls: Vec<Value> = tools.iter().map(|t| call(cat, t)).collect();
        slots.push((
            format!(
                "{TODO}(multi): a request that needs workflow `{name}` ({}), in that order",
                tools.join(" then ")
            ),
            json!({ "calls": calls, "order": "exact" }),
        ));
    }
    // neg / (k + neg) >= 10%  <=>  neg >= k / 9.
    let negatives = slots.len().div_ceil(9).max(1);
    for _ in 0..negatives {
        slots.push((
            format!("{TODO}(negative): a request near this server's domain that no tool serves; the right answer calls nothing"),
            json!({ "calls": [] }),
        ));
    }

    let prefix = Some(slug(cat.server.name.trim_end_matches("-mcp")))
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| "case".into());
    let total = slots.len();
    let held = ((total as f64) * o.holdout).ceil() as usize;
    let mut order: Vec<(Vec<u8>, usize)> = (0..total)
        .map(|i| {
            let mut h = Sha256::new();
            h.update(o.seed.to_le_bytes());
            h.update((i as u64).to_le_bytes());
            (h.finalize().to_vec(), i)
        })
        .collect();
    order.sort();
    let holdout: Vec<usize> = order.iter().take(held).map(|(_, i)| *i).collect();

    let cases = slots
        .into_iter()
        .enumerate()
        .map(|(i, (input, expected))| {
            let mut c = json!({ "id": format!("{prefix}-{:03}", i + 1), "input": input, "expected": expected });
            if holdout.contains(&i) {
                c["holdout"] = json!(true);
            }
            c
        })
        .collect();
    Skeleton {
        cases,
        spec_yaml: spec_yaml(cat, &prefix, &o.tools_file),
        readme: README.replace("{server}", &cat.server.name),
        results_yaml: RESULTS_YAML.replace("{prefix}", &prefix),
    }
}

fn spec_yaml(cat: &ToolCatalog, prefix: &str, tools_file: &str) -> String {
    format!(
        r#"# Written by `lt mcp evals init`. Fill in every case's `input` (see README.md), then:
#   lt mcp evals check lighttrack.yml          # coverage, schema validity, leaks
#   lt-runner spec check --spec lighttrack.yml # are the checks sensitive? (zero model calls)
#   lt-runner bench --spec lighttrack.yml --gate
name: {prefix}-tools
attempts: 20
mutants: {{ per_case: 4, must_kill: 1.0 }}
rubric:
  threshold: 1.0
  dimensions:
    - {{ key: tool_name, kind: tool_call, weight: 2, floor: 1, check: {{ part: name }} }}
    - {{ key: tool_args, kind: tool_call, weight: 1, check: {{ part: args }} }}
    - {{ key: no_extra_calls, kind: tool_call, weight: 1, check: {{ part: extra }} }}
targets:
  - label: gpt-5.4-mini
    provider: openai
    model: gpt-5.4-mini
    system_prompt: >-
      You operate the {server} tools for a user. Call a tool when one fits the request; when none
      does, answer without calling any.
    tools_file: {tools_file}
cases_file: cases.jsonl
"#,
        server = cat.server.name,
    )
}

/// Lane 2 (M8): the same cases, run through the server's own eval harness, which executes read-only
/// calls, records destructive ones as intents and answers with the transcript.
const RESULTS_YAML: &str = r#"# Written by `lt mcp evals init --results`. Lane 2: the server's eval harness (`npm run eval`,
# or `python -m <module>.eval`) runs a model with the server's tools, executes read-only calls,
# records destructive ones as intents (never run), and answers with the transcript. Give cases a
# per-call `result: {"/field": {"eq": ...}}` and a reference `answer`; lighttrack.yml ignores both.
#   lt-runner spec check --spec results.yml   # are the result checks sensitive? (zero model calls)
#   lt-runner bench --spec results.yml --gate
# `answer_correct` is judge-scored: until the judge is calibrated on this rubric, a regression
# exits 4 (unverified), not 3.
name: {prefix}-results
mutants: { per_case: 4, must_kill: 1.0 }
rubric:
  threshold: 0.9
  dimensions:
    - { key: tool_name, kind: tool_call, weight: 2, floor: 1, check: { part: name } }
    - { key: tool_args, kind: tool_call, weight: 1, check: { part: args } }
    - { key: no_extra_calls, kind: tool_call, weight: 1, check: { part: extra } }
    - { key: tool_result, kind: tool_call, weight: 2, floor: 1, check: { part: result } }
    - key: answer_correct
      description: >-
        Does the reply tell the user what the reference answer says? Wording may differ; facts,
        numbers and names may not. A reply that invents a fact the reference lacks is wrong.
      weight: 2
      anchors:
        - "1.0 = every fact the reference states is stated correctly"
        - "0.5 = partly correct, or a fact is missing"
        - "0 = wrong, missing, or contradicts the reference"
targets:
  - label: harness
    http: http://127.0.0.1:8788/eval
cases_file: cases.jsonl
"#;

const README: &str = r#"# Tool-use suite for {server}

`cases.jsonl` holds one case per line: a user request (`input`) and the tool calls a correct
answer makes (`expected`). `lt mcp evals init` chose the slots; you write the requests.

## Writing a request

- Write what a real user of {server} would type. Never name the tool, and never copy words from
  a tool's description: `lt mcp evals check` refuses an input whose 8-word run appears in a
  description (`MF-EVAL-LEAK`), because a description that quotes the test proves nothing.
- Replace every `"TODO"` value with the value your request names, e.g. the id the user gives.
- `direct`, `paraphrase` and `indirect` slots ask for the same tool three ways. `confusable` slots
  must be answered by the named tool and not by its look-alike. `negative` slots are requests near
  the domain that no tool serves: the right answer calls nothing.
- Constrain what matters. Each argument takes exactly one operator: `eq`, `in`, `regex` (with an
  `example`), `range`, `contains`, `present`, or `any`. `any` is a declared "I don't care";
  `lt-runner spec check` reports it as blindness, so use it only when that is true.
- Cases marked `holdout: true` are written the same way. `lt-runner try` never shows them to the
  agent tuning descriptions; the CI gate always runs them. Do not move or remove the marker.

## Then

```text
lt mcp evals check lighttrack.yml            # exit 1 on any error
lt-runner spec check --spec lighttrack.yml   # exit 0 only when every mutant is killed
lt-runner bench --spec lighttrack.yml --gate # the gate CI runs
```
"#;
