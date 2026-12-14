# Writing `mcp/inventory.json` by hand

Use this when the API has no OpenAPI document: read the routes, handlers and client SDKs, and
write one operation per endpoint. `lt mcp lint mcp/inventory.json` validates the result, and
`lt mcp plan` reads it exactly like a scanned one.

```json
{
  "schema": "lighttrack-mcp-inventory/1",
  "source": { "kind": "code", "ref": "src/routes/", "digest": "<sha256 of what you read, or empty>" },
  "service": { "name": "petstore", "base_url": "https://petstore.example.com/v1",
               "auth": [{ "id": "api_key", "kind": "api_key", "in": "header", "name": "X-API-Key",
                          "env": "PETSTORE_API_KEY" }] },
  "operations": [{
    "id": "findPets", "method": "GET", "path": "/pets",
    "summary": "Find pets by status or tag", "description": "…", "tags": ["pets"],
    "params": [{ "name": "status", "in": "query", "required": false,
                 "schema": { "type": "string", "enum": ["available", "pending", "sold"] } }],
    "body": null, "body_required": false, "response": { "type": "array" },
    "auth": ["api_key"], "paging": { "style": "cursor", "param": "cursor", "next": "next_cursor" },
    "mutating": false, "destructive": false, "idempotent": true, "deprecated": false,
    "source_ref": "src/routes/pets.ts:42"
  }]
}
```

- `paging.style` is `none`, `cursor` (`param`, `next`), `offset` (`param`) or `page` (`param`).
- `mutating` is true for anything that changes server state; `destructive` for deletes and
  overwrites that cannot be undone; `idempotent` when repeating the call has no further effect.
- `auth[].env` names the environment variable the server reads the credential from. Never write a
  credential value anywhere in this file.
- `source_ref` points at where you read the operation, so a reviewer can check it.
