// Turning an upstream answer into a tool result, and any failure into `isError` with a message the
// model can act on. JSON-RPC errors are left to the SDK (unknown tool, malformed request).

import type { CallToolResult } from "@modelcontextprotocol/server";
import type * as z from "zod";

import { UpstreamError, type Answer } from "./upstream.js";

export type Format = "concise" | "detailed";

export interface Paging {
  /** Where the next cursor comes back: a body field or a response header. */
  next?: string;
}

export function ok(structured: Record<string, unknown>): CallToolResult {
  return {
    content: [{ type: "text", text: JSON.stringify(structured) }],
    structuredContent: structured,
  };
}

export function fail(message: string): CallToolResult {
  return { content: [{ type: "text", text: message }], isError: true };
}

/** Run a handler body; every failure becomes an `isError` result, never a thrown error. */
export async function run(body: () => Promise<CallToolResult>): Promise<CallToolResult> {
  try {
    return await body();
  } catch (e) {
    if (e instanceof UpstreamError) return fail(e.message);
    const why = e instanceof Error ? e.message : String(e);
    return fail(`The tool failed unexpectedly: ${why}`);
  }
}

/**
 * Shape an answer to the tool's output schema. `concise` keeps only the schema's fields (zod
 * strips the rest); `detailed` keeps everything the API sent, once it has passed the schema.
 */
export function shaped(
  schema: z.ZodType,
  answer: Answer,
  format: Format = "concise",
  paging?: Paging,
): CallToolResult {
  const raw = answer.body;
  const data: Record<string, unknown> =
    raw === undefined || raw === null
      ? { ok: true }
      : Array.isArray(raw)
        ? { items: raw }
        : typeof raw === "object"
          ? { ...(raw as Record<string, unknown>) }
          : { value: raw };
  if (paging?.next) {
    const next = data[paging.next] ?? answer.headers.get(paging.next) ?? undefined;
    if (typeof next === "string" && next !== "") data.nextCursor = next;
  }
  const parsed = schema.safeParse(data);
  if (!parsed.success) {
    return fail(
      `The API's answer did not match this tool's output schema (${parsed.error.issues.length} issue(s), first at '${parsed.error.issues[0]?.path.join(".")}'). The server needs updating.`,
    );
  }
  const out = format === "detailed" ? data : { ...(parsed.data as Record<string, unknown>) };
  // The MCP-facing cursor survives `concise` even when the output schema does not declare it.
  if (data.nextCursor !== undefined) out.nextCursor = data.nextCursor;
  return ok(out);
}
