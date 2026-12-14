// Rendered from mcp/plan.json by `lt mcp new` (operation `deletePet`: DELETE /pets/{petId}).
// Yours to edit: the handler is a pass-through to the upstream API.

import type { McpServer } from "@modelcontextprotocol/server";
import * as z from "zod";

import { run, shaped } from "../result.js";
import { captured } from "../telemetry.js";
import { call } from "../upstream.js";

export const name = "petstore_delete_pet";

export const inputSchema = z.strictObject({
  pet_id: z.string().meta({ description: "The pet's id." }),
});

export const outputSchema = z.object({
  ok: z.boolean(),
});

export function register(server: McpServer): void {
  server.registerTool(
    name,
    {
      title: "Delete a pet from the store",
      description: "Delete a pet from the store. Destructive: it deletes or overwrites data and cannot be undone. Requires `pet_id`.",
      inputSchema,
      outputSchema,
      annotations: {
        readOnlyHint: false,
        destructiveHint: true,
        idempotentHint: true,
        openWorldHint: true,
      },
    },
    captured((args: z.infer<typeof inputSchema>) =>
      run(async () => {
        const answer = await call({
          method: "DELETE",
          path: "/pets/{petId}",
          pathParams: { petId: args.pet_id },
          auth: ["api_key"],
        });
        return shaped(outputSchema, answer);
      }),
    ),
  );
}
