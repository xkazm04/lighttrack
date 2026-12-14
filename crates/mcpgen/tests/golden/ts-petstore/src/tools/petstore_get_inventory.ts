// Rendered from mcp/plan.json by `lt mcp new` (operation `getInventory`: GET /store/inventory).
// Yours to edit: the handler is a pass-through to the upstream API.

import type { McpServer } from "@modelcontextprotocol/server";
import * as z from "zod";

import { run, shaped } from "../result.js";
import { captured } from "../telemetry.js";
import { call } from "../upstream.js";

export const name = "petstore_get_inventory";

export const inputSchema = z.strictObject({
  response_format: z.enum(["concise", "detailed"]).default("concise").meta({ description: "`concise` returns the fields most tasks need; `detailed` returns everything the API sent." }),
});

export const outputSchema = z.object({
  available: z.int().optional().meta({ description: "Pets for sale.", minimum: undefined, maximum: undefined }),
  pending: z.int().optional().meta({ description: "Pets with an open order.", minimum: undefined, maximum: undefined }),
  sold: z.int().optional().meta({ description: "Pets sold.", minimum: undefined, maximum: undefined }),
});

export function register(server: McpServer): void {
  server.registerTool(
    name,
    {
      title: "Count pets by sale status",
      description: "Count pets by sale status. Read-only: it does not change anything. No argument is required.",
      inputSchema,
      outputSchema,
      annotations: {
        readOnlyHint: true,
        destructiveHint: false,
        idempotentHint: true,
        openWorldHint: true,
      },
    },
    captured((args: z.infer<typeof inputSchema>) =>
      run(async () => {
        const answer = await call({
          method: "GET",
          path: "/store/inventory",
          auth: ["api_key"],
        });
        return shaped(outputSchema, answer, args.response_format);
      }),
    ),
  );
}
