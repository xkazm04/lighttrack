// `npm run catalog`: ask the built server for tools/list over an in-memory transport and write it
// as a LightTrack tool catalog (`lighttrack-tool-catalog/1`) to evals/mcp/tools.json, the file
// `lt mcp lint`, `lt mcp evals init` and a spec's `tools_file` read.

import { mkdirSync, writeFileSync } from "node:fs";

import { Client } from "@modelcontextprotocol/client";
import { InMemoryTransport } from "@modelcontextprotocol/server";

import { PROTOCOL_VERSION, SERVER } from "../src/config.js";
import { createServer } from "../src/server.js";

const OUT = "evals/mcp/tools.json";

const [clientSide, serverSide] = InMemoryTransport.createLinkedPair();
await createServer().connect(serverSide);
const client = new Client({ name: "lighttrack-catalog", version: "1.0.0" });
await client.connect(clientSide);
const { tools } = await client.listTools();
await client.close();

const catalog = {
  schema: "lighttrack-tool-catalog/1",
  server: { name: SERVER.name, version: SERVER.version },
  protocol_version: PROTOCOL_VERSION,
  captured_at: new Date().toISOString(),
  tools: tools.map((t) => ({
    name: t.name,
    ...(t.title ? { title: t.title } : {}),
    description: t.description ?? "",
    input_schema: t.inputSchema,
    ...(t.outputSchema ? { output_schema: t.outputSchema } : {}),
    annotations: {
      read_only: t.annotations?.readOnlyHint,
      destructive: t.annotations?.destructiveHint,
      idempotent: t.annotations?.idempotentHint,
      open_world: t.annotations?.openWorldHint,
    },
  })),
};

mkdirSync("evals/mcp", { recursive: true });
writeFileSync(OUT, `${JSON.stringify(catalog, null, 2)}\n`);
console.error(`wrote ${OUT} (${tools.length} tools)`);
