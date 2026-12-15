//! The plan-wide Python files: `config.py` (identity, upstream, credentials by name), `server.py`
//! (registration in plan order, the middleware) and `tests/samples.py` (what the suite exercises).

use serde_json::{json, Map, Value};

use crate::plan::{Plan, PlannedTool};
use crate::render::env::Env;
use crate::render::{sample, RenderedFile};
use crate::Paging;

use super::literal::{lit, py_str};
use super::tool::Rendered;

const HEADER: &str = "Rendered from mcp/plan.json by `lt mcp new`.";

pub(super) fn config(plan: &Plan, env: &Env, module: &str) -> RenderedFile {
    let s = &plan.server;
    let mut server = json!({ "name": s.name, "version": s.version });
    if let Some(t) = &s.title {
        server["title"] = json!(t);
    }
    let mut auth = Map::new();
    for a in &env.auth {
        let mut fields = Map::new();
        fields.insert("kind".into(), json!(a.kind));
        if let Some(v) = &a.scheme {
            fields.insert("scheme".into(), json!(v));
        }
        if let Some(v) = &a.location {
            fields.insert("in".into(), json!(v));
        }
        if let Some(v) = &a.name {
            fields.insert("name".into(), json!(v));
        }
        fields.insert("env".into(), json!(a.env));
        auth.insert(a.id.clone(), Value::Object(fields));
    }
    let contents = format!(
        "\"\"\"{HEADER} The server's identity, upstream and credentials\n\
         (by environment variable NAME only; values are read at call time and never logged).\"\"\"\n\n\
         SERVER: dict[str, str] = {server}\n\n\
         #: The MCP protocol revision this server was rendered for.\n\
         PROTOCOL_VERSION = {spec}\n\n\
         DEFAULT_BASE_URL = {base}\n\
         BASE_URL_ENV = {base_env}\n\n\
         #: Security schemes by id: `kind`, optional `scheme` / `in` / `name`, and the `env` variable.\n\
         AUTH: dict[str, dict[str, str]] = {auth}\n\n\
         #: Scopes every HTTP request's token must carry unless MCP_AUTH_SCOPES says otherwise.\n\
         OAUTH_SCOPES: list[str] = {scopes}\n",
        server = lit(&server, 0),
        spec = py_str(crate::versions::spec_revision()),
        base = py_str(&env.base_url),
        base_env = py_str(&env.base_url_env),
        auth = lit(&Value::Object(auth), 0),
        scopes = lit(&json!(plan.server.oauth.as_ref().map_or(&[][..], |o| &o.scopes[..])), 0),
    );
    RenderedFile {
        path: format!("src/{module}/config.py"),
        contents,
    }
}

pub(super) fn server(tools: &[Rendered], module: &str) -> RenderedFile {
    let imports: String = tools
        .iter()
        .map(|t| format!("from .tools import {}\n", t.module))
        .collect();
    let list: String = tools
        .iter()
        .map(|t| format!("    {}.TOOL,\n", t.module))
        .collect();
    let contents = format!(
        "\"\"\"{HEADER} Tools register in plan order, which is the order\n\
         tools/list answers in.\"\"\"\n\n\
         from mcp.server import MCPServer\n\
         from mcp.server.auth.provider import TokenVerifier\n\
         from mcp.server.auth.settings import AuthSettings\n\n\
         from .config import SERVER\n\
         from .telemetry import Capture\n\
         {imports}\
         from .validation import StrictArguments\n\n\
         TOOLS = [\n{list}]\n\n\n\
         def create_server(\n\
         \x20   *, token_verifier: TokenVerifier | None = None, auth: AuthSettings | None = None\n\
         ) -> MCPServer:\n\
         \x20   # `token_verifier` and `auth` are the HTTP entry's (http/app.py); stdio passes neither.\n\
         \x20   # The SDK records one span per request (its OpenTelemetry middleware is on by default); it\n\
         \x20   # goes nowhere until telemetry.py registers an exporter. These middlewares run inside that\n\
         \x20   # span: arguments are checked first, so a rejected call is never captured.\n\
         \x20   return MCPServer(\n\
         \x20       SERVER[\"name\"],\n\
         \x20       title=SERVER.get(\"title\"),\n\
         \x20       version=SERVER[\"version\"],\n\
         \x20       tools=list(TOOLS),\n\
         \x20       middleware=[StrictArguments(TOOLS), Capture()],\n\
         \x20       token_verifier=token_verifier,\n\
         \x20       auth=auth,\n\
         \x20   )\n",
    );
    RenderedFile {
        path: format!("src/{module}/server.py"),
        contents,
    }
}

pub(super) fn samples(plan: &Plan, env: &Env) -> RenderedFile {
    let mut env_values = Map::new();
    for a in &env.auth {
        env_values.insert(a.env.clone(), json!("test-credential"));
    }
    let mut all = Map::new();
    for t in &plan.tools {
        all.insert(t.name.clone(), one(t, env));
    }
    let contents = format!(
        "\"\"\"{HEADER} Per tool: a valid call, an upstream answer that\n\
         satisfies the output schema, an invalid call, the credentials it needs, and its paging fields.\"\"\"\n\n\
         ENV = {env}\n\n\
         SAMPLES = {samples}\n",
        env = lit(&Value::Object(env_values), 0),
        samples = lit(&Value::Object(all), 0),
    );
    RenderedFile {
        path: "tests/samples.py".into(),
        contents,
    }
}

fn one(t: &PlannedTool, env: &Env) -> Value {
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
    let mut out = json!({ "args": args, "upstream": upstream, "credentials": credentials });
    if let Some(bad) = sample::invalid(&t.input_schema, &args) {
        out["invalid"] = bad;
    }
    // Cursor paging is wired only when the cursor argument exists (see `call::shape`).
    let has = |p: &str| {
        t.input_schema
            .pointer(&format!("/properties/{p}"))
            .is_some()
    };
    if let Paging::Cursor {
        param,
        next: Some(next),
    } = &t.paging
    {
        if has(param) {
            out["paging"] = json!({ "param": param, "next": next });
        }
    }
    out
}
