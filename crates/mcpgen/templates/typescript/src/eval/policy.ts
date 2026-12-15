// The destructive-as-intent rule: which calls the eval harness may execute, decided from each tool's
// annotations in tools/list, read with MCP's defaults (readOnlyHint false, destructiveHint true when
// absent, so an unannotated tool counts as destructive).
//
// - read-only tools run against the upstream;
// - destructive tools NEVER run: the call is recorded as an intent and scored on name and arguments;
// - non-destructive writes are recorded as intents too, unless MCP_EVAL_SANDBOX=1 declares that the
//   upstream is a sandbox, in which case they run.

import type { Tool } from "@modelcontextprotocol/client";

export type Effect = "read" | "write" | "destructive";

export function effectOf(annotations: Tool["annotations"]): Effect {
  if (annotations?.readOnlyHint === true) return "read";
  if (annotations?.destructiveHint === false) return "write";
  return "destructive";
}

/** Whether a call to a tool with this effect is executed, rather than recorded as an intent. */
export function executes(effect: Effect, sandbox: boolean): boolean {
  return effect === "read" || (effect === "write" && sandbox);
}

export function sandboxed(env: NodeJS.ProcessEnv = process.env): boolean {
  return env.MCP_EVAL_SANDBOX?.trim() === "1";
}

/** What the model is told about a call it made that was recorded and not run. */
export const INTENT_NOTE =
  "Recorded, not executed: this evaluation never runs a tool that changes data. Continue as if the call succeeded.";
