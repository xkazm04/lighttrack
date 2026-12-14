// Rendered from mcp/plan.json by `lt mcp new` (operation `addPet`: POST /pets).
// Yours to edit: the handler is a pass-through to the upstream API.

import type { McpServer } from "@modelcontextprotocol/server";
import * as z from "zod";

import { run, shaped } from "../result.js";
import { captured } from "../telemetry.js";
import { call } from "../upstream.js";

export const name = "petstore_add_pet";

export const inputSchema = z.strictObject({
  name: z.string().meta({ description: "The pet's name." }),
  status: z.enum(["available", "pending", "sold"]).optional().meta({ description: "Where the pet is in the sale process." }),
  tag: z.string().optional().meta({ description: "A free-text tag, e.g. a breed." }),
});

export const outputSchema = z.object({
  id: z.string().meta({ description: "The pet's id." }),
  name: z.string().meta({ description: "The pet's name." }),
  status: z.enum(["available", "pending", "sold"]).meta({ description: "Where the pet is in the sale process." }),
  tag: z.string().optional().meta({ description: "A free-text tag, e.g. a breed." }),
});

export function register(server: McpServer): void {
  server.registerTool(
    name,
    {
      title: "Add a pet to the store",
      description: "Add a pet to the store. It changes data on the server. Requires `name`.",
      inputSchema,
      outputSchema,
      annotations: {
        readOnlyHint: false,
        destructiveHint: false,
        idempotentHint: false,
        openWorldHint: true,
      },
    },
    captured((args: z.infer<typeof inputSchema>) =>
      run(async () => {
        const answer = await call({
          method: "POST",
          path: "/pets",
          body: { name: args.name, status: args.status, tag: args.tag },
          auth: ["api_key"],
        });
        return shaped(outputSchema, answer);
      }),
    ),
  );
}
