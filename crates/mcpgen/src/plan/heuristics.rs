//! `lt mcp plan`: a first proposal from an inventory. Every operation becomes one tool unless a rule
//! excludes it; GET-by-id operations also become resource templates. The descriptions written here
//! are scaffolding the agent is expected to rewrite — but they already say what the tool does,
//! whether it changes anything, and how it pages, so a plan nobody curated still lints clean.

use std::collections::BTreeMap;

use lighttrack_core::ToolAnnotations;

use super::{
    args, naming, Exclusion, Plan, PlanServer, PlannedPrompt, PlannedResource, PlannedTool,
    PromptArg, PLAN_SCHEMA,
};
use crate::finding::{Finding, Severity};
use crate::inventory::{Inventory, Operation};

/// A resource (first path segment past any version) with this many tools earns a consolidation hint.
const CRUD_SPRAWL: usize = 5;

pub fn propose(inv: &Inventory) -> Plan {
    let prefix = naming::prefix(&inv.service.name);
    let mut tools = Vec::new();
    let mut excluded = Vec::new();
    let mut resources = Vec::new();
    for op in &inv.operations {
        if op.deprecated {
            excluded.push(Exclusion {
                operation: op.id.clone(),
                rule: "deprecated".into(),
                reason: "the API marks this operation deprecated".into(),
            });
            continue;
        }
        if let Some(why) = crate::lint::sec::secret_operation(op) {
            excluded.push(Exclusion {
                operation: op.id.clone(),
                rule: "MF-SEC-01".into(),
                reason: why,
            });
            continue;
        }
        let tool = tool(&prefix, op);
        if let Some(r) = resource(&prefix, op, &tool.name) {
            resources.push(r);
        }
        tools.push(tool);
    }
    let mut plan = Plan {
        schema: PLAN_SCHEMA.to_string(),
        inventory_digest: inv.source.digest.clone(),
        server: PlanServer {
            name: format!("{}-mcp", inv.service.name),
            title: None,
            version: "0.1.0".into(),
            prefix: prefix.clone(),
            transport: "stdio".into(),
            base_url: inv.service.base_url.clone(),
            auth: inv.service.auth.clone(),
            oauth: None,
        },
        prompts: prompts(&prefix, inv, &tools),
        tools,
        resources,
        workflows: Vec::new(),
        excluded,
        findings: Vec::new(),
    };
    let mut findings = crate::lint::lint_plan(&plan, Some(inv));
    findings.extend(sprawl(&plan));
    crate::finding::sort(&mut findings);
    plan.findings = findings;
    plan
}

fn tool(prefix: &str, op: &Operation) -> PlannedTool {
    let response_format = !op.mutating && op.response.is_some();
    let (input_schema, bindings) = args::input(op, response_format);
    PlannedTool {
        name: naming::tool_name(prefix, &op.id),
        title: op.summary.clone().map(|s| trim_period(&s)),
        description: describe(op, &input_schema),
        operation: op.id.clone(),
        method: op.method.clone(),
        path: op.path.clone(),
        input_schema,
        output_schema: Some(args::output(op)),
        annotations: ToolAnnotations {
            read_only: Some(!op.mutating),
            destructive: Some(op.mutating && op.destructive),
            idempotent: Some(op.idempotent),
            open_world: Some(true),
        },
        paging: op.paging.clone(),
        response_format,
        bindings,
        auth: op.auth.clone(),
    }
}

/// What the tool does, whether it changes anything, how it pages, and what it takes — at least three
/// sentences (`MF-DESC-01`).
fn describe(op: &Operation, input: &serde_json::Value) -> String {
    let mut s: Vec<String> = Vec::new();
    match &op.summary {
        Some(sum) => s.push(sentence(sum)),
        None => s.push(format!(
            "Calls `{} {}` on the upstream API.",
            op.method, op.path
        )),
    }
    if let Some(d) = &op.description {
        let first = d.split("\n\n").next().unwrap_or("").trim();
        if !first.is_empty() && Some(first) != op.summary.as_deref().map(str::trim) {
            s.push(sentence(first));
        }
    }
    s.push(
        if !op.mutating {
            "Read-only: it does not change anything."
        } else if op.destructive {
            "Destructive: it deletes or overwrites data and cannot be undone."
        } else {
            "It changes data on the server."
        }
        .to_string(),
    );
    if !op.paging.is_none() {
        s.push("Returns one page; when the result has `nextCursor`, call again with it as `cursor` for the next page.".into());
    }
    let mut required: Vec<String> = input
        .get("required")
        .and_then(|r| r.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(|x| format!("`{x}`")))
                .collect()
        })
        .unwrap_or_default();
    required.sort();
    if required.is_empty() {
        s.push("No argument is required.".into());
    } else {
        s.push(format!("Requires {}.", required.join(", ")));
    }
    s.join(" ")
}

fn sentence(t: &str) -> String {
    let t = t.trim().replace('\n', " ");
    if t.ends_with(['.', '!', '?']) {
        t
    } else {
        format!("{t}.")
    }
}

fn trim_period(t: &str) -> String {
    t.trim().trim_end_matches('.').to_string()
}

/// A GET-by-id (not paged, ending in a path parameter) is also offered as a resource template.
fn resource(prefix: &str, op: &Operation, tool: &str) -> Option<PlannedResource> {
    if op.method != "GET" || !op.paging.is_none() || !op.path.ends_with('}') {
        return None;
    }
    Some(PlannedResource {
        uri_template: format!("{prefix}://{}", op.path.trim_start_matches('/')),
        name: tool.to_string(),
        title: op.summary.clone().map(|s| trim_period(&s)),
        description: op
            .summary
            .clone()
            .map(|s| sentence(&s))
            .unwrap_or_else(|| format!("The resource at `{}`.", op.path)),
        operation: op.id.clone(),
    })
}

/// One prompt stub per tag that still has a tool (at most five), or one for the whole service when
/// nothing is tagged.
fn prompts(prefix: &str, inv: &Inventory, tools: &[PlannedTool]) -> Vec<PlannedPrompt> {
    let mut tags: Vec<&String> = inv
        .operations
        .iter()
        .filter(|o| tools.iter().any(|t| t.operation == o.id))
        .flat_map(|o| o.tags.iter())
        .collect();
    tags.sort();
    tags.dedup();
    let goal = PromptArg {
        name: "goal".into(),
        description: "What the user wants to get done.".into(),
        required: true,
    };
    if tags.is_empty() {
        return vec![PlannedPrompt {
            name: format!("{prefix}_task"),
            title: None,
            description: format!("Start a task with the {} tools.", inv.service.name),
            arguments: vec![goal],
        }];
    }
    tags.into_iter()
        .take(5)
        .map(|t| PlannedPrompt {
            name: format!("{prefix}_{}_task", naming::snake(t)),
            title: None,
            description: format!("Start a `{t}` task with the {} tools.", inv.service.name),
            arguments: vec![goal.clone()],
        })
        .collect()
}

/// `MF-CRUD-01` (info): a resource with many tools is a candidate for consolidation.
fn sprawl(plan: &Plan) -> Vec<Finding> {
    let mut by: BTreeMap<String, usize> = BTreeMap::new();
    for t in &plan.tools {
        let segs: Vec<&str> = t.path.split('/').filter(|s| !s.is_empty()).collect();
        let first = segs
            .iter()
            .find(|s| !is_version(s) && !s.starts_with('{'))
            .copied()
            .unwrap_or("");
        *by.entry(first.to_string()).or_default() += 1;
    }
    by.into_iter()
        .filter(|(r, n)| !r.is_empty() && *n >= CRUD_SPRAWL)
        .map(|(r, n)| {
            Finding::new(
                "MF-CRUD-01",
                Severity::Info,
                format!("/{r}"),
                format!("{n} tools act on `{r}`; consider consolidating them (one tool with an `action` or a filter argument) so a model has fewer near-identical choices"),
            )
        })
        .collect()
}

fn is_version(s: &str) -> bool {
    s.len() >= 2 && s.starts_with('v') && s[1..].chars().all(|c| c.is_ascii_digit())
}
