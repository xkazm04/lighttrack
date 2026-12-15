#!/usr/bin/env node
// Wiring only: the server over Streamable HTTP on MCP_HTTP_HOST:MCP_HTTP_PORT (127.0.0.1:8789), an
// OAuth resource server when MCP_AUTH_ISSUER is set. stdio stays the default entry (`npm start`).
// Diagnostics go to stderr.

import { createServer as createHttpServer } from "node:http";

import { toNodeHandler } from "@modelcontextprotocol/node";

import { SERVER } from "../config.js";
import { TOOLS } from "../server.js";
import { startTelemetry } from "../telemetry.js";
import { httpApp } from "./app.js";
import { remoteKeys, verifier } from "./auth.js";
import { type HttpConfig, httpConfig } from "./config.js";

let cfg: HttpConfig;
try {
  cfg = httpConfig(process.env, TOOLS);
} catch (e) {
  console.error(e instanceof Error ? e.message : String(e));
  process.exit(1);
}
const oauth = cfg.oauth;
const app = httpApp(cfg, oauth && verifier(oauth.issuer, cfg.resource, remoteKeys(oauth.jwksUrl)));
const telemetry = startTelemetry();
const server = createHttpServer(toNodeHandler(app, { onerror: (e) => console.error(`http: ${e.message}`) }));

let closing: Promise<void> | undefined;
function close(): Promise<void> {
  closing ??= new Promise<void>((done) => server.close(() => done()))
    .then(() => app.close())
    .catch(() => undefined)
    .then(() => telemetry?.shutdown());
  return closing;
}
for (const signal of ["SIGINT", "SIGTERM"] as const) {
  process.on(signal, () => void close().finally(() => process.exit(0)));
}

server.listen(cfg.port, cfg.host, () => {
  const auth = oauth ? `OAuth resource server for ${oauth.issuer}` : "no authentication (read-only tools, loopback)";
  console.error(
    `${SERVER.name} ${SERVER.version} on ${cfg.resource.href}, ${auth}${telemetry ? `, reporting tool calls to ${process.env.LIGHTTRACK_URL}` : ""}`,
  );
});
