"""Rendered from mcp/plan.json by `lt mcp new`. The server's identity, upstream and credentials
(by environment variable NAME only; values are read at call time and never logged)."""

SERVER: dict[str, str] = {
    "name": "petstore-mcp",
    "version": "0.1.0",
}

#: The MCP protocol revision this server was rendered for.
PROTOCOL_VERSION = "2026-07-28"

DEFAULT_BASE_URL = "https://petstore.example.com/v1"
BASE_URL_ENV = "PETSTORE_BASE_URL"

#: Security schemes by id: `kind`, optional `scheme` / `in` / `name`, and the `env` variable.
AUTH: dict[str, dict[str, str]] = {
    "api_key": {
        "env": "PETSTORE_API_KEY",
        "in": "header",
        "kind": "api_key",
        "name": "X-API-Key",
    },
}

#: Scopes every HTTP request's token must carry unless MCP_AUTH_SCOPES says otherwise.
OAUTH_SCOPES: list[str] = []
