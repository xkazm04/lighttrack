#!/usr/bin/env node
// Wiring only: the eval harness (lane 2) on MCP_EVAL_HOST:MCP_EVAL_PORT, loopback by default. Point a
// LightTrack spec's `http:` target at http://127.0.0.1:8788/eval. Diagnostics go to stderr.

import { SERVER } from "../config.js";
import { evalServer, refuseHost } from "./http.js";

const host = process.env.MCP_EVAL_HOST?.trim() || "127.0.0.1";
const port = Number(process.env.MCP_EVAL_PORT ?? 8788);
const refused = refuseHost(host);
if (refused) {
  console.error(refused);
  process.exit(1);
}
const server = evalServer();
server.listen(port, host, () => {
  console.error(`${SERVER.name} eval harness on http://${host}:${port}/eval (model ${process.env.MCP_EVAL_MODEL ?? "unset"})`);
});
for (const signal of ["SIGINT", "SIGTERM"] as const) {
  process.on(signal, () => server.close(() => process.exit(0)));
}
