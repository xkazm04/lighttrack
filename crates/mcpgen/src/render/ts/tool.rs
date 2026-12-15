//! One file per tool: its zod schemas, annotations, and a pass-through handler that maps the
//! plan's argument bindings onto the upstream request. The handler is a stub the user owns.

use crate::plan::PlannedTool;
use crate::render::call;
use crate::render::env::Env;
use crate::render::zod::{self, Mode};
use crate::render::{js_key, js_member, js_str, RenderedFile};

pub(super) struct Rendered {
    /// The file stem under `src/tools/`.
    pub(super) module: String,
    /// The import binding in `server.ts`.
    pub(super) ident: String,
    /// The body field or header carrying the next cursor, when cursor paging is fully wired.
    pub(super) next: Option<String>,
    pub(super) file: RenderedFile,
}

pub(super) fn render(t: &PlannedTool, env: &Env) -> Result<Rendered, String> {
    let shape = call::shape(t, env)?;
    let arg = |a: &str| js_member("args", a);
    let entries = |pairs: &[(String, String)]| -> Vec<String> {
        pairs
            .iter()
            .map(|(name, a)| format!("{}: {}", js_key(name), arg(a)))
            .collect()
    };

    let mut call = vec![
        format!("method: {}", js_str(&t.method.to_ascii_uppercase())),
        format!("path: {}", js_str(&t.path)),
    ];
    for (key, pairs) in [
        ("pathParams", &shape.path_params),
        ("query", &shape.query),
        ("headers", &shape.headers),
        ("body", &shape.body),
    ] {
        if !pairs.is_empty() {
            call.push(format!("{key}: {{ {} }}", entries(pairs).join(", ")));
        }
    }
    if !t.auth.is_empty() {
        let ids: Vec<String> = t.auth.iter().map(|a| js_str(a)).collect();
        call.push(format!("auth: [{}]", ids.join(", ")));
    }
    let format = if shape.format_arg {
        arg("response_format")
    } else {
        "undefined".into()
    };
    let shaped = match &shape.next {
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
         export const annotations = {{\n\
         \x20 readOnlyHint: {ro},\n\
         \x20 destructiveHint: {de},\n\
         \x20 idempotentHint: {id},\n\
         \x20 openWorldHint: {ow},\n\
         }};\n\n\
         export function register(server: McpServer): void {{\n\
         \x20 server.registerTool(\n\
         \x20   name,\n\
         \x20   {{\n{title}\
         \x20     description: {description},\n\
         \x20     inputSchema,\n\
         \x20     outputSchema,\n\
         \x20     annotations,\n\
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
        file: RenderedFile {
            path: format!("src/tools/{module}.ts"),
            contents,
        },
        module,
        ident,
        next: shape.next,
    })
}
