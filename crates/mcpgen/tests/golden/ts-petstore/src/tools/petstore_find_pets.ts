// Rendered from mcp/plan.json by `lt mcp new` (operation `findPets`: GET /pets).
// Yours to edit: the handler is a pass-through to the upstream API.

import type { McpServer } from "@modelcontextprotocol/server";
import * as z from "zod";

import { run, shaped } from "../result.js";
import { captured } from "../telemetry.js";
import { call } from "../upstream.js";

export const name = "petstore_find_pets";

export const inputSchema = z.strictObject({
  cursor: z.string().optional().meta({ description: "Opaque cursor from a previous call's `nextCursor`; omit for the first page." }),
  limit: z.int().max(200).default(50).meta({ description: "Maximum pets per page.", minimum: undefined }),
  response_format: z.enum(["concise", "detailed"]).default("concise").meta({ description: "`concise` returns the fields most tasks need; `detailed` returns everything the API sent." }),
  status: z.enum(["available", "pending", "sold"]).optional().meta({ description: "Where the pet is in the sale process." }),
  tag: z.string().optional().meta({ description: "Only pets carrying this tag." }),
});

export const outputSchema = z.object({
  items: z.array(z.object({
    id: z.string().meta({ description: "The pet's id." }),
    name: z.string().meta({ description: "The pet's name." }),
    status: z.enum(["available", "pending", "sold"]).meta({ description: "Where the pet is in the sale process." }),
    tag: z.string().optional().meta({ description: "A free-text tag, e.g. a breed." }),
  })),
  nextCursor: z.string().optional().meta({ description: "Pass as `cursor` to get the next page; absent on the last page." }),
  next_cursor: z.string().optional().meta({ description: "Cursor for the next page; absent on the last." }),
});

export function register(server: McpServer): void {
  server.registerTool(
    name,
    {
      title: "Find pets in the store by status or tag",
      description: "Find pets in the store by status or tag. Lists pets, newest first. Filter by sale status or by tag; both filters combine with AND. Read-only: it does not change anything. Returns one page; when the result has `nextCursor`, call again with it as `cursor` for the next page. No argument is required.",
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
          path: "/pets",
          query: { status: args.status, tag: args.tag, limit: args.limit, cursor: args.cursor },
          auth: ["api_key"],
        });
        return shaped(outputSchema, answer, args.response_format, { next: "next_cursor" });
      }),
    ),
  );
}
