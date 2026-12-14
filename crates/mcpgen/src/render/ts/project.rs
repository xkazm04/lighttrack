//! The plan-wide files: `src/config.ts` (identity, upstream, credentials by name), `src/server.ts`
//! (registration in plan order) and `test/samples.ts` (what the static test suite exercises).

use serde_json::{json, Map, Value};

use crate::inventory::AuthScheme;
use crate::plan::{Plan, PlannedTool};
use crate::render::{env_stem, js_key, js_str, sample, RenderedFile};
use crate::Paging;

use super::tool::Rendered;

/// The environment a rendered server reads: the base-URL override and one variable per scheme.
pub(super) struct Env {
    pub(super) base_url_env: String,
    pub(super) base_url: String,
    pub(super) auth: Vec<AuthScheme>,
}

impl Env {
    pub(super) fn of(plan: &Plan) -> Result<Env, String> {
        let s = &plan.server;
        for a in &s.auth {
            let ok =
                !a.env.is_empty() && a.env.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !ok {
                return Err(format!(
                    "security scheme `{}` names environment variable `{}`; use letters, digits and _",
                    a.id, a.env
                ));
            }
        }
        Ok(Env {
            base_url_env: format!("{}_BASE_URL", env_stem(&s.prefix)),
            base_url: s.base_url.clone().unwrap_or_default(),
            auth: s.auth.clone(),
        })
    }

    pub(super) fn scheme(&self, id: &str) -> Option<&AuthScheme> {
        self.auth.iter().find(|a| a.id == id)
    }
}

const HEADER: &str = "// Rendered from mcp/plan.json by `lt mcp new`.";

pub(super) fn config(plan: &Plan, env: &Env) -> RenderedFile {
    let s = &plan.server;
    let title = s
        .title
        .as_ref()
        .map_or_else(String::new, |t| format!("  title: {},\n", js_str(t)));
    let auth: Vec<String> = env
        .auth
        .iter()
        .map(|a| {
            let mut fields = vec![format!("kind: {}", js_str(&a.kind))];
            if let Some(v) = &a.scheme {
                fields.push(format!("scheme: {}", js_str(v)));
            }
            if let Some(v) = &a.location {
                fields.push(format!("in: {}", js_str(v)));
            }
            if let Some(v) = &a.name {
                fields.push(format!("name: {}", js_str(v)));
            }
            fields.push(format!("env: {}", js_str(&a.env)));
            format!("  {}: {{ {} }},\n", js_key(&a.id), fields.join(", "))
        })
        .collect();
    let contents = format!(
        "{HEADER} The server's identity, upstream and credentials\n\
         // (by environment variable NAME only; values are read at call time and never logged).\n\n\
         export const SERVER = {{\n  name: {name},\n  version: {version},\n{title}}} as const;\n\n\
         /** The MCP protocol revision this server was rendered for. */\n\
         export const PROTOCOL_VERSION = {spec};\n\n\
         export const DEFAULT_BASE_URL = {base};\n\
         export const BASE_URL_ENV = {base_env};\n\n\
         export interface AuthScheme {{\n  kind: string;\n  scheme?: string;\n  in?: string;\n  name?: string;\n  env: string;\n}}\n\n\
         export const AUTH: Record<string, AuthScheme> = {{\n{auth}}};\n",
        name = js_str(&s.name),
        version = js_str(&s.version),
        spec = js_str(crate::versions::spec_revision()),
        base = js_str(&env.base_url),
        base_env = js_str(&env.base_url_env),
        auth = auth.concat(),
    );
    RenderedFile {
        path: "src/config.ts".into(),
        contents,
    }
}

pub(super) fn server(tools: &[Rendered]) -> RenderedFile {
    let imports: String = tools
        .iter()
        .map(|t| {
            format!(
                "import * as {} from \"./tools/{}.js\";\n",
                t.ident, t.module
            )
        })
        .collect();
    let list: Vec<&str> = tools.iter().map(|t| t.ident.as_str()).collect();
    let contents = format!(
        "{HEADER} Tools register in plan order, which is the order\n\
         // tools/list answers in.\n\n\
         import {{ McpServer }} from \"@modelcontextprotocol/server\";\n\n\
         import {{ SERVER }} from \"./config.js\";\n{imports}\n\
         export const TOOLS = [\n  {list},\n] as const;\n\n\
         export function createServer(): McpServer {{\n\
         \x20 // openTelemetry: the SDK records one span per request (a SERVER span per tools/call); it\n\
         \x20 // goes nowhere until telemetry.ts registers an exporter.\n\
         \x20 const server = new McpServer({{ ...SERVER }}, {{ openTelemetry: true }});\n\
         \x20 for (const tool of TOOLS) tool.register(server);\n\
         \x20 return server;\n}}\n",
        list = list.join(",\n  "),
    );
    RenderedFile {
        path: "src/server.ts".into(),
        contents,
    }
}

pub(super) fn samples(plan: &Plan, env: &Env, tools: &[Rendered]) -> RenderedFile {
    let mut env_values = Map::new();
    for a in &env.auth {
        env_values.insert(a.env.clone(), json!("test-credential"));
    }
    let mut entries = String::new();
    for (t, r) in plan.tools.iter().zip(tools) {
        entries.push_str(&format!("  {}: {},\n", js_key(&t.name), one(t, env, r)));
    }
    let contents = format!(
        "{HEADER} Per tool: a valid call, an upstream answer that\n\
         // satisfies the output schema, an invalid call, the credentials it needs, and its paging fields.\n\n\
         export interface Sample {{\n\
         \x20 args: Record<string, unknown>;\n\
         \x20 upstream: unknown;\n\
         \x20 invalid?: Record<string, unknown>;\n\
         \x20 credentials: string[];\n\
         \x20 paging?: {{ param: string; next: string }};\n}}\n\n\
         export const ENV: Record<string, string> = {env};\n\n\
         export const SAMPLES: Record<string, Sample> = {{\n{entries}}};\n",
        env = Value::Object(env_values),
    );
    RenderedFile {
        path: "test/samples.ts".into(),
        contents,
    }
}

fn one(t: &PlannedTool, env: &Env, r: &Rendered) -> String {
    let args = sample::sample(&t.input_schema);
    let args = if args.is_object() { args } else { json!({}) };
    let upstream = t
        .output_schema
        .as_ref()
        .map_or_else(|| json!({}), sample::sample);
    let credentials: Vec<Value> = t
        .auth
        .iter()
        .filter_map(|id| env.scheme(id))
        .map(|a| json!(a.env))
        .collect();
    let mut fields = vec![format!("args: {args}"), format!("upstream: {upstream}")];
    if let Some(bad) = sample::invalid(&t.input_schema, &args) {
        fields.push(format!("invalid: {bad}"));
    }
    fields.push(format!("credentials: {}", Value::Array(credentials)));
    if let (Paging::Cursor { param, .. }, Some(next)) = (&t.paging, &r.next) {
        fields.push(format!(
            "paging: {}",
            json!({ "param": param, "next": next })
        ));
    }
    format!("{{ {} }}", fields.join(", "))
}
