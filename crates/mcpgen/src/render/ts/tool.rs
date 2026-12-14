//! One file per tool: its zod schemas, annotations, and a pass-through handler that maps the
//! plan's argument bindings onto the upstream request. The handler is a stub the user owns.

use serde_json::Value;

use crate::plan::PlannedTool;
use crate::render::zod::{self, Mode};
use crate::render::{js_member, js_str, RenderedFile};
use crate::Paging;

use super::project::Env;

pub(super) struct Rendered {
    pub(super) name: String,
    /// The file stem under `src/tools/`.
    pub(super) module: String,
    /// The import binding in `server.ts`.
    pub(super) ident: String,
    /// The body field or header carrying the next cursor, when cursor paging is fully wired.
    pub(super) next: Option<String>,
    pub(super) file: RenderedFile,
}

pub(super) fn render(t: &PlannedTool, env: &Env) -> Result<Rendered, String> {
    let props = t
        .input_schema
        .get("properties")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let has = |arg: &str| props.contains_key(arg);
    let arg = |a: &str| js_member("args", a);

    let mut path_params = Vec::new();
    let mut query = Vec::new();
    let mut headers = Vec::new();
    let mut body = Vec::new();
    for b in &t.bindings {
        if !has(&b.arg) {
            return Err(format!(
                "{}: binding for `{}` names no argument in its input schema",
                t.name, b.arg
            ));
        }
        let entry = format!("{}: {}", crate::render::js_key(&b.name), arg(&b.arg));
        match b.location.as_str() {
            "path" => path_params.push(entry),
            "query" => query.push(entry),
            "header" => headers.push(entry),
            "body" => body.push(entry),
            other => return Err(format!("{}: binding `{}` is `in: {other}`", t.name, b.arg)),
        }
    }
    let mut next = None;
    match &t.paging {
        Paging::Cursor { param, next: n } if has(param) => {
            if !t.bindings.iter().any(|b| &b.arg == param) {
                query.push(format!("{}: {}", crate::render::js_key(param), arg(param)));
            }
            next = n.clone();
        }
        Paging::Offset { param } | Paging::Page { param }
            if has(param) && !t.bindings.iter().any(|b| &b.arg == param) =>
        {
            query.push(format!("{}: {}", crate::render::js_key(param), arg(param)));
        }
        _ => {}
    }
    for id in &t.auth {
        if env.scheme(id).is_none() {
            return Err(format!(
                "{}: auth `{id}` is not a security scheme of the server",
                t.name
            ));
        }
    }

    let mut call = vec![
        format!("method: {}", js_str(&t.method.to_ascii_uppercase())),
        format!("path: {}", js_str(&t.path)),
    ];
    for (key, entries) in [
        ("pathParams", &path_params),
        ("query", &query),
        ("headers", &headers),
        ("body", &body),
    ] {
        if !entries.is_empty() {
            call.push(format!("{key}: {{ {} }}", entries.join(", ")));
        }
    }
    if !t.auth.is_empty() {
        let ids: Vec<String> = t.auth.iter().map(|a| js_str(a)).collect();
        call.push(format!("auth: [{}]", ids.join(", ")));
    }
    let format = if t.response_format && has("response_format") {
        arg("response_format")
    } else {
        "undefined".into()
    };
    let shaped = match &next {
        Some(n) => format!(
            "shaped(outputSchema, answer, {format}, {{ next: {} }})",
            js_str(n)
        ),
        None if format == "undefined" => "shaped(outputSchema, answer)".into(),
        None => format!("shaped(outputSchema, answer, {format})"),
    };

    let a = &t.annotations;
    let hint = |v: Option<bool>| v.map_or("undefined".to_string(), |b| b.to_string());
    let title = t
        .title
        .as_ref()
        .map_or_else(String::new, |x| format!("      title: {},\n", js_str(x)));
    let output = t.output_schema.as_ref().map_or_else(
        || "z.looseObject({})".into(),
        |s| zod::emit(s, Mode::Output, 0),
    );
    let contents = format!(
        "// Rendered from mcp/plan.json by `lt mcp new` (operation `{op}`: {method} {path}).\n\
         // Yours to edit: the handler is a pass-through to the upstream API.\n\n\
         import type {{ McpServer }} from \"@modelcontextprotocol/server\";\n\
         import * as z from \"zod\";\n\n\
         import {{ run, shaped }} from \"../result.js\";\n\
         import {{ captured }} from \"../telemetry.js\";\n\
         import {{ call }} from \"../upstream.js\";\n\n\
         export const name = {name};\n\n\
         export const inputSchema = {input};\n\n\
         export const outputSchema = {output};\n\n\
         export function register(server: McpServer): void {{\n\
         \x20 server.registerTool(\n\
         \x20   name,\n\
         \x20   {{\n{title}\
         \x20     description: {description},\n\
         \x20     inputSchema,\n\
         \x20     outputSchema,\n\
         \x20     annotations: {{\n\
         \x20       readOnlyHint: {ro},\n\
         \x20       destructiveHint: {de},\n\
         \x20       idempotentHint: {id},\n\
         \x20       openWorldHint: {ow},\n\
         \x20     }},\n\
         \x20   }},\n\
         \x20   captured((args: z.infer<typeof inputSchema>) =>\n\
         \x20     run(async () => {{\n\
         \x20       const answer = await call({{\n{call}\
         \x20       }});\n\
         \x20       return {shaped};\n\
         \x20     }}),\n\
         \x20   ),\n\
         \x20 );\n}}\n",
        op = t.operation,
        method = t.method.to_ascii_uppercase(),
        path = t.path,
        name = js_str(&t.name),
        input = zod::emit(&t.input_schema, Mode::Input, 0),
        description = js_str(&t.description),
        ro = hint(a.read_only),
        de = hint(a.destructive),
        id = hint(a.idempotent),
        ow = hint(a.open_world),
        call = call
            .iter()
            .map(|c| format!("          {c},\n"))
            .collect::<String>(),
    );
    let module: String = t
        .name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut ident: String = module.replace('-', "_");
    if ident.starts_with(|c: char| c.is_ascii_digit()) {
        ident.insert(0, '_');
    }
    Ok(Rendered {
        name: t.name.clone(),
        file: RenderedFile {
            path: format!("src/tools/{module}.ts"),
            contents,
        },
        module,
        ident,
        next,
    })
}
