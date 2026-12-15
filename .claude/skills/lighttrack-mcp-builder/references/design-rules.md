# Tool design rules

`lt mcp lint` enforces the mechanical half of these (rule ids in brackets); the rest is judgment.

## Names [MF-NAME-01, MF-NAME-02]

- `^[A-Za-z0-9_-]{1,64}$` — the intersection of what MCP clients and model APIs accept. No dots.
- One shared prefix per server (`petstore_…`), then verb and noun: `petstore_find_pets`,
  `petstore_get_order_by_id`. Same verb for the same kind of action across the server.

## Descriptions [MF-DESC-01, MF-DESC-02]

Three or four sentences, in this order:

1. What it does, in the user's words (not the endpoint's).
2. What it returns, and how much (one page; a count; one record).
3. When to use it *instead of its nearest neighbour* — the sentence that prevents confusion.
4. What it changes, and what it requires ("Destructive: …", "Requires `pet_id`.").

Two descriptions with a word-set overlap of 0.6 or more are flagged as confusable; rewrite one of
them, or merge the tools. Never put example values from a test case into a description.

## Inputs and outputs [MF-SCHEMA-01, MF-PAGE-01, MF-OUT-01]

- Every argument has a type and a description; `additionalProperties: false`.
- Lists are paged: a `cursor` argument in, `nextCursor` out, a default `limit` of 20 or less.
- Every tool declares an `outputSchema`; `response_format: concise | detailed` where the full record
  is large.

## Annotations [MF-ANNOT-01]

Set all four: `readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint`. A read-only
tool is never destructive. A DELETE is destructive; a PUT is idempotent.

## Security [MF-SEC-01, MF-SEC-02]

- No tool mints, rotates or returns credentials; no argument carries one. Credentials come from
  the server's environment.
- A remote (HTTP) server authenticates its callers; stdio servers inherit the client's trust. For
  a server served over HTTP, set `server.transport: "streamable_http"` and declare
  `server.oauth: {"scopes": [...]}` in the plan; `server.auth` (the credentials the server uses
  toward its API) does not count as authenticating anyone, and `MF-SEC-02` says so.
