// Lane 2's harness: one eval case, end to end. The server's own tools are connected over an
// in-memory client, offered to the model, and the tool loop runs for at most MCP_EVAL_MAX_STEPS
// model turns. Read-only calls are executed; the rest follow the destructive-as-intent rule in
// policy.ts. The answer is the transcript LightTrack scores:
//   {"tool_calls":[{"name","arguments","result"?,"is_error"?,"intent"?}],"answer":"..."}
// No exporter is started here: eval traffic never becomes production tool-call telemetry.

import { Client } from "@modelcontextprotocol/client";
import type { CallToolResult } from "@modelcontextprotocol/client";
import { InMemoryTransport } from "@modelcontextprotocol/server";

import { SERVER } from "../config.js";
import { createServer } from "../server.js";
import { complete, modelConfig, type RequestedCall } from "./model.js";
import { effectOf, executes, INTENT_NOTE, sandboxed, type Effect } from "./policy.js";

export interface RecordedCall {
  name: string;
  arguments: unknown;
  result?: unknown;
  is_error?: boolean;
  intent?: boolean;
}

export interface Transcript {
  tool_calls: RecordedCall[];
  answer: string;
  /** Set when the loop hit MCP_EVAL_MAX_STEPS before the model answered. */
  stopped?: "max_steps";
}

export interface CaseResult {
  transcript: Transcript;
  usage: { input_tokens: number; output_tokens: number };
}

export const DEFAULT_SYSTEM_PROMPT =
  "You operate this server's tools for a user. Call a tool when one fits the request, then answer " +
  "the user from what the tools returned. When no tool fits, answer without calling one.";

const DEFAULT_MAX_STEPS = 8;

export async function runCase(
  input: string,
  opts: { systemPrompt?: string; env?: NodeJS.ProcessEnv } = {},
): Promise<CaseResult> {
  const env = opts.env ?? process.env;
  const cfg = modelConfig(env);
  const sandbox = sandboxed(env);
  const steps = Math.max(1, Number(env.MCP_EVAL_MAX_STEPS ?? DEFAULT_MAX_STEPS) || DEFAULT_MAX_STEPS);

  const [clientSide, serverSide] = InMemoryTransport.createLinkedPair();
  await createServer().connect(serverSide);
  const client = new Client({ name: "lighttrack-eval", version: SERVER.version });
  await client.connect(clientSide);
  try {
    const { tools } = await client.listTools();
    const effects = new Map<string, Effect>(tools.map((t) => [t.name, effectOf(t.annotations)]));
    const offered = tools.map((t) => ({
      type: "function",
      function: { name: t.name, description: t.description ?? "", parameters: t.inputSchema },
    }));
    const messages: unknown[] = [
      { role: "system", content: opts.systemPrompt ?? DEFAULT_SYSTEM_PROMPT },
      { role: "user", content: input },
    ];
    const calls: RecordedCall[] = [];
    const usage = { input_tokens: 0, output_tokens: 0 };
    for (let step = 0; step < steps; step++) {
      const turn = await complete(cfg, messages, offered);
      usage.input_tokens += turn.inputTokens;
      usage.output_tokens += turn.outputTokens;
      if (turn.calls.length === 0) {
        return { transcript: { tool_calls: calls, answer: turn.content }, usage };
      }
      messages.push({
        role: "assistant",
        content: turn.content || null,
        tool_calls: turn.calls.map((c) => ({
          id: c.id,
          type: "function",
          function: { name: c.name, arguments: c.arguments },
        })),
      });
      for (const c of turn.calls) {
        const { recorded, reply } = await invoke(client, c, effects, sandbox);
        calls.push(recorded);
        messages.push({ role: "tool", tool_call_id: c.id, content: reply });
      }
    }
    return { transcript: { tool_calls: calls, answer: "", stopped: "max_steps" }, usage };
  } finally {
    await client.close();
  }
}

/** Execute one requested call, or record it as an intent; `reply` is what the model is told. */
async function invoke(
  client: Client,
  c: RequestedCall,
  effects: Map<string, Effect>,
  sandbox: boolean,
): Promise<{ recorded: RecordedCall; reply: string }> {
  let args: unknown;
  try {
    args = c.arguments.trim() === "" ? {} : JSON.parse(c.arguments);
  } catch {
    const why = "The arguments were not valid JSON; send a JSON object.";
    return { recorded: { name: c.name, arguments: c.arguments, result: why, is_error: true }, reply: why };
  }
  const effect = effects.get(c.name);
  if (effect === undefined) {
    const why = `There is no tool named '${c.name}'.`;
    return { recorded: { name: c.name, arguments: args, result: why, is_error: true }, reply: why };
  }
  if (!executes(effect, sandbox)) {
    return { recorded: { name: c.name, arguments: args, intent: true }, reply: INTENT_NOTE };
  }
  let r: CallToolResult;
  try {
    r = (await client.callTool({ name: c.name, arguments: args as Record<string, unknown> })) as CallToolResult;
  } catch (e) {
    const why = e instanceof Error ? e.message : String(e);
    return { recorded: { name: c.name, arguments: args, result: why, is_error: true }, reply: why };
  }
  const text = (r.content ?? [])
    .map((part) => (part.type === "text" ? part.text : ""))
    .join("");
  const result = r.structuredContent ?? parsed(text);
  const recorded: RecordedCall = { name: c.name, arguments: args, result };
  if (r.isError) recorded.is_error = true;
  return { recorded, reply: text || JSON.stringify(result ?? null) };
}

function parsed(text: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    return text;
  }
}
