#!/usr/bin/env node
// Wiring only: telemetry, the server, the stdio transport. Diagnostics go to stderr; stdout is the
// protocol channel.

import { StdioServerTransport } from "@modelcontextprotocol/server/stdio";

import { SERVER } from "./config.js";
import { createServer } from "./server.js";
import { startTelemetry } from "./telemetry.js";

const telemetry = startTelemetry();
const server = createServer();

let closing: Promise<void> | undefined;
function close(): Promise<void> {
  closing ??= server
    .close()
    .catch(() => undefined)
    .then(() => telemetry?.shutdown());
  return closing;
}
process.stdin.on("end", () => void close());
for (const signal of ["SIGINT", "SIGTERM"] as const) {
  process.on(signal, () => void close().finally(() => process.exit(0)));
}

await server.connect(new StdioServerTransport());
console.error(
  `${SERVER.name} ${SERVER.version} on stdio${telemetry ? `, reporting tool calls to ${process.env.LIGHTTRACK_URL}` : ""}`,
);
