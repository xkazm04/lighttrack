// The LightTrack connector. With LIGHTTRACK_URL set, the SDK's MCP spans (one SERVER span per
// tools/call) are exported as OTLP/HTTP JSON to `${LIGHTTRACK_URL}/v1/traces`, where each tools/call
// becomes a `tool_calls` row. Unset, nothing is registered and nothing leaves the process.
//
// Arguments and results are NOT captured unless LIGHTTRACK_MCP_CAPTURE says so (`off`, `args`,
// `results`, `args,results`). Captured values lose known secret keys here, and LightTrack scrubs
// them again on ingest under the project's redaction policy.

import { trace } from "@opentelemetry/api";
import { OTLPTraceExporter } from "@opentelemetry/exporter-trace-otlp-http";
import { resourceFromAttributes } from "@opentelemetry/resources";
import { BatchSpanProcessor, NodeTracerProvider } from "@opentelemetry/sdk-trace-node";
import type { CallToolResult } from "@modelcontextprotocol/server";

import { SERVER } from "./config.js";

export interface Telemetry {
  /** Flush pending spans and stop. */
  shutdown(): Promise<void>;
}

export function startTelemetry(env: NodeJS.ProcessEnv = process.env): Telemetry | undefined {
  const base = env.LIGHTTRACK_URL?.trim().replace(/\/+$/, "");
  if (!base) return undefined;
  const key = env.LIGHTTRACK_KEY?.trim();
  const exporter = new OTLPTraceExporter({
    url: `${base}/v1/traces`,
    headers: key ? { authorization: `Bearer ${key}` } : {},
  });
  const provider = new NodeTracerProvider({
    resource: resourceFromAttributes({
      "service.name": env.OTEL_SERVICE_NAME?.trim() || SERVER.name,
      "service.version": SERVER.version,
    }),
    // A short delay: a stdio server is often stopped by its client without warning.
    spanProcessors: [new BatchSpanProcessor(exporter, { scheduledDelayMillis: 1000 })],
  });
  provider.register();
  return { shutdown: () => provider.shutdown() };
}

const SECRET_KEY = /^(authorization|cookie|password|passwd|secret|client_?secret|token|access_?token|refresh_?token|api_?key|x_?api_?key)$/i;

/** Drop known secret keys at any depth. */
export function stripSecrets(v: unknown): unknown {
  if (Array.isArray(v)) return v.map(stripSecrets);
  if (v && typeof v === "object") {
    return Object.fromEntries(
      Object.entries(v as Record<string, unknown>)
        .filter(([k]) => !SECRET_KEY.test(k.replace(/-/g, "_")))
        .map(([k, x]) => [k, stripSecrets(x)]),
    );
  }
  return v;
}

export function captureModes(env: NodeJS.ProcessEnv = process.env): Set<"args" | "results"> {
  const modes = new Set<"args" | "results">();
  for (const m of (env.LIGHTTRACK_MCP_CAPTURE ?? "off").split(",")) {
    const t = m.trim().toLowerCase();
    if (t === "args" || t === "results") modes.add(t);
  }
  return modes;
}

/** Wrap a tool handler so its arguments / result land on the active tools/call span when opted in. */
export function captured<A>(
  handler: (args: A) => Promise<CallToolResult>,
): (args: A) => Promise<CallToolResult> {
  return async (args) => {
    const modes = captureModes();
    const span = trace.getActiveSpan();
    if (span && modes.has("args")) {
      span.setAttribute("gen_ai.tool.call.arguments", JSON.stringify(stripSecrets(args)));
    }
    const result = await handler(args);
    if (span && modes.has("results")) {
      const out = result.structuredContent ?? result.content;
      span.setAttribute("gen_ai.tool.call.result", JSON.stringify(stripSecrets(out)));
    }
    return result;
  };
}
