// Rendered from mcp/plan.json by `lt mcp new` (operation `getPetById`: GET /pets/{petId}).
// Yours to edit: the handler is a pass-through to the upstream API.

import type { McpServer } from "@modelcontextprotocol/server";
import * as z from "zod";

import { run, shaped } from "../result.js";
import { captured } from "../telemetry.js";
import { call } from "../upstream.js";

export const name = "petstore_get_pet_by_id";

export const inputSchema = z.strictObject({
  pet_id: z.string().meta({ description: "The pet's id." }),
  response_format: z.enum(["concise", "detailed"]).default("concise").meta({ description: "`concise` returns the fields most tasks need; `detailed` returns everything the API sent." }),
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
      title: "Get one pet by its id",
      description: "Get one pet by its id. Read-only: it does not change anything. Requires `pet_id`.",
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
          path: "/pets/{petId}",
          pathParams: { petId: args.pet_id },
          auth: ["api_key"],
        });
        return shaped(outputSchema, answer, args.response_format);
      }),
    ),
  );
}
