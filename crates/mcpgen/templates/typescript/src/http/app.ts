// The HTTP face as a fetch handler: the MCP endpoint (stateless Streamable HTTP, with the SDK's
// fallback for clients that still send `initialize`), its RFC 9728 Protected Resource Metadata, and
// the guards in front of it: Host and Origin (DNS rebinding), then the bearer token when OAuth is on.

import {
  createMcpHandler,
  getOAuthProtectedResourceMetadataUrl,
  hostHeaderValidationResponse,
  type OAuthTokenVerifier,
  originValidationResponse,
  requireBearerAuth,
} from "@modelcontextprotocol/server";

import { SERVER } from "../config.js";
import { createServer } from "../server.js";
import type { HttpConfig } from "./config.js";

export interface HttpApp {
  fetch(request: Request): Promise<Response>;
  close(): Promise<void>;
  /** Where the metadata is served, as advertised in every 401 and 403. */
  metadataUrl: string;
}

export function httpApp(cfg: HttpConfig, verifier?: OAuthTokenVerifier): HttpApp {
  if (cfg.oauth && !verifier) throw new Error("OAuth is configured but no token verifier was given");
  const mcp = createMcpHandler(createServer, { onerror: (e) => console.error(`mcp: ${e.message}`) });
  const metadataUrl = getOAuthProtectedResourceMetadataUrl(cfg.resource);
  const metadataPath = new URL(metadataUrl).pathname;
  const gate =
    cfg.oauth && verifier
      ? requireBearerAuth({
          verifier,
          requiredScopes: cfg.oauth.scopes,
          resourceMetadataUrl: metadataUrl,
          expectedResource: cfg.resource,
        })
      : undefined;
  const metadata = cfg.oauth && {
    resource: cfg.resourceId,
    authorization_servers: [cfg.oauth.issuer],
    ...(cfg.oauth.scopes.length > 0 ? { scopes_supported: cfg.oauth.scopes } : {}),
    bearer_methods_supported: ["header"],
    resource_name: (SERVER as { title?: string }).title ?? SERVER.name,
  };

  async function handle(request: Request): Promise<Response> {
    const refused = hostHeaderValidationResponse(request, cfg.hosts) ?? originValidationResponse(request, cfg.origins);
    if (refused) return refused;
    const path = new URL(request.url).pathname;
    if (metadata && path === metadataPath) {
      if (request.method !== "GET" && request.method !== "HEAD") {
        return new Response(null, { status: 405, headers: { allow: "GET, HEAD" } });
      }
      return Response.json(metadata);
    }
    if (path !== cfg.resource.pathname) return Response.json({ error: "not found" }, { status: 404 });
    if (!gate) return mcp.fetch(request);
    const auth = await gate(request);
    if (auth instanceof Response) return auth;
    return mcp.fetch(request, { authInfo: auth });
  }

  return { fetch: handle, close: () => mcp.close(), metadataUrl };
}
