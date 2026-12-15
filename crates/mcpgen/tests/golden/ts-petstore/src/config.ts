// Rendered from mcp/plan.json by `lt mcp new`. The server's identity, upstream and credentials
// (by environment variable NAME only; values are read at call time and never logged).

export const SERVER = {
  name: "petstore-mcp",
  version: "0.1.0",
} as const;

/** The MCP protocol revision this server was rendered for. */
export const PROTOCOL_VERSION = "2026-07-28";

export const DEFAULT_BASE_URL = "https://petstore.example.com/v1";
export const BASE_URL_ENV = "PETSTORE_BASE_URL";

export interface AuthScheme {
  kind: string;
  scheme?: string;
  in?: string;
  name?: string;
  env: string;
}

export const AUTH: Record<string, AuthScheme> = {
  api_key: { kind: "api_key", in: "header", name: "X-API-Key", env: "PETSTORE_API_KEY" },
};

/** Scopes every HTTP request's token must carry unless `MCP_AUTH_SCOPES` says otherwise. */
export const OAUTH_SCOPES: readonly string[] = [];
