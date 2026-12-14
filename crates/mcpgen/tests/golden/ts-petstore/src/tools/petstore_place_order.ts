// Rendered from mcp/plan.json by `lt mcp new` (operation `placeOrder`: POST /store/orders).
// Yours to edit: the handler is a pass-through to the upstream API.

import type { McpServer } from "@modelcontextprotocol/server";
import * as z from "zod";

import { run, shaped } from "../result.js";
import { captured } from "../telemetry.js";
import { call } from "../upstream.js";

export const name = "petstore_place_order";

export const inputSchema = z.strictObject({
  pet_id: z.string().meta({ description: "The pet to order." }),
  quantity: z.int().min(1).meta({ description: "How many.", maximum: undefined }),
});

export const outputSchema = z.object({
  id: z.string().meta({ description: "The order's id." }),
  pet_id: z.string().meta({ description: "The pet being ordered." }),
  quantity: z.int().min(1).meta({ description: "How many.", maximum: undefined }),
  status: z.enum(["placed", "approved", "delivered"]).meta({ description: "The order's state." }),
});

export function register(server: McpServer): void {
  server.registerTool(
    name,
    {
      title: "Place an order for a pet",
      description: "Place an order for a pet. It changes data on the server. Requires `pet_id`, `quantity`.",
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
          path: "/store/orders",
          body: { pet_id: args.pet_id, quantity: args.quantity },
          auth: ["api_key"],
        });
        return shaped(outputSchema, answer);
      }),
    ),
  );
}
