// Rendered from mcp/plan.json by `lt mcp new` (operation `getOrderById`: GET /store/orders/{orderId}).
// Yours to edit: the handler is a pass-through to the upstream API.

import type { McpServer } from "@modelcontextprotocol/server";
import * as z from "zod";

import { run, shaped } from "../result.js";
import { captured } from "../telemetry.js";
import { call } from "../upstream.js";

export const name = "petstore_get_order_by_id";

export const inputSchema = z.strictObject({
  order_id: z.string().meta({ description: "The order's id." }),
  response_format: z.enum(["concise", "detailed"]).default("concise").meta({ description: "`concise` returns the fields most tasks need; `detailed` returns everything the API sent." }),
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
      title: "Get one order by its id",
      description: "Get one order by its id. Read-only: it does not change anything. Requires `order_id`.",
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
          path: "/store/orders/{orderId}",
          pathParams: { orderId: args.order_id },
          auth: ["api_key"],
        });
        return shaped(outputSchema, answer, args.response_format);
      }),
    ),
  );
}
