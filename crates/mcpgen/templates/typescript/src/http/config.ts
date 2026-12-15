// The HTTP entry's configuration and the refusals that keep it safe. Pure: it reads an environment
// and the registered tools' annotations, and returns a config or throws saying why not.
//
// MF-SEC-02 at run time: a tool that is not `readOnlyHint: true` is never served over HTTP without
// OAuth, and nothing is served off loopback without it, since anyone who can reach the port would
// spend this server's upstream credential.

import { OAUTH_SCOPES } from "../config.js";

export interface OAuthConfig {
  /** Compared exactly with each token's `iss`. */
  issuer: string;
  jwksUrl: URL;
  /** Every token must carry all of these. */
  scopes: string[];
}

export interface HttpConfig {
  host: string;
  port: number;
  /** The canonical URL of the MCP endpoint: the tokens' audience and the metadata's `resource`. */
  resource: URL;
  /** `resource` as written (no trailing slash added), for the metadata document. */
  resourceId: string;
  /** Hostnames accepted in `Host`, and in `Origin` when one is sent. */
  hosts: string[];
  origins: string[];
  oauth?: OAuthConfig;
}

export interface ToolLike {
  name: string;
  annotations: { readOnlyHint?: boolean };
}

const LOOPBACK = ["localhost", "127.0.0.1", "[::1]"];

export function isLoopback(hostname: string): boolean {
  const h = hostname.replace(/^\[(.*)\]$/, "$1");
  return h === "localhost" || h === "::1" || /^127\.\d+\.\d+\.\d+$/.test(h);
}

/** Tools that can change something: everything not declared `readOnlyHint: true`. */
export function mutatingTools(tools: readonly ToolLike[]): string[] {
  return tools.filter((t) => t.annotations.readOnlyHint !== true).map((t) => t.name);
}

export function httpConfig(env: NodeJS.ProcessEnv, tools: readonly ToolLike[]): HttpConfig {
  const host = env.MCP_HTTP_HOST?.trim() || "127.0.0.1";
  const port = Number(env.MCP_HTTP_PORT?.trim() || 8789);
  if (!Number.isInteger(port) || port < 0 || port > 65535) {
    throw new Error(`MCP_HTTP_PORT must be a port number, got ${env.MCP_HTTP_PORT}`);
  }
  const loopback = isLoopback(host);
  const resourceId = env.MCP_RESOURCE_URL?.trim() || `http://${host.includes(":") ? `[${host}]` : host}:${port}/mcp`;
  const resource = absolute("MCP_RESOURCE_URL", resourceId);
  if (resource.hash) throw new Error("MCP_RESOURCE_URL must not carry a #fragment");

  let oauth: OAuthConfig | undefined;
  const issuer = env.MCP_AUTH_ISSUER?.trim();
  if (issuer) {
    secure("MCP_AUTH_ISSUER", absolute("MCP_AUTH_ISSUER", issuer));
    const jwks = env.MCP_AUTH_JWKS_URL?.trim();
    if (!jwks) {
      throw new Error(
        "MCP_AUTH_ISSUER is set but MCP_AUTH_JWKS_URL is not: tokens are verified against the authorization server's published keys",
      );
    }
    const listed = env.MCP_AUTH_SCOPES?.trim();
    const scopes = listed ? listed.split(/[\s,]+/).filter(Boolean) : [...OAUTH_SCOPES];
    oauth = { issuer, jwksUrl: secure("MCP_AUTH_JWKS_URL", absolute("MCP_AUTH_JWKS_URL", jwks)), scopes };
    secure("MCP_RESOURCE_URL", resource);
  } else {
    const mutating = mutatingTools(tools);
    if (mutating.length > 0) {
      throw new Error(
        `MF-SEC-02: refusing to serve ${mutating.join(", ")} over HTTP without authentication; anyone who can reach the port could call ${mutating.length === 1 ? "it" : "them"}. Set MCP_AUTH_ISSUER and MCP_AUTH_JWKS_URL (an OAuth authorization server), or use stdio (npm start).`,
      );
    }
    if (!loopback || !isLoopback(resource.hostname)) {
      const where = loopback ? `serve ${resource.href}` : `listen on ${host}`;
      throw new Error(
        `refusing to ${where} without authentication: anyone who can reach it would spend this server's upstream credential. Set MCP_AUTH_ISSUER and MCP_AUTH_JWKS_URL, or keep it on 127.0.0.1.`,
      );
    }
  }
  const hosts = [...new Set([...(loopback ? LOOPBACK : []), resource.hostname])];
  const extra = (env.MCP_ALLOWED_ORIGINS ?? "").split(",").map((s) => s.trim()).filter(Boolean);
  return { host, port, resource, resourceId, hosts, origins: [...new Set([...hosts, ...extra])], oauth };
}

function absolute(name: string, value: string): URL {
  let url: URL;
  try {
    url = new URL(value);
  } catch {
    throw new Error(`${name} must be an absolute URL, got ${value}`);
  }
  if (url.protocol !== "https:" && url.protocol !== "http:") throw new Error(`${name} must be http(s), got ${value}`);
  return url;
}

function secure(name: string, url: URL): URL {
  if (url.protocol !== "https:" && !isLoopback(url.hostname)) {
    throw new Error(`${name} must be https unless it is loopback, got ${url.href}`);
  }
  return url;
}
