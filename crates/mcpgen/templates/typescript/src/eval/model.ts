// The model the eval harness drives: any OpenAI-compatible chat-completions endpoint
// (MCP_EVAL_BASE_URL, MCP_EVAL_API_KEY, MCP_EVAL_MODEL). The key is sent as a bearer token and is
// never logged or echoed in an error.

export interface ModelConfig {
  baseUrl: string;
  apiKey?: string;
  model: string;
}

export interface RequestedCall {
  id: string;
  name: string;
  /** The arguments as the model sent them: JSON text. */
  arguments: string;
}

export interface Turn {
  content: string;
  calls: RequestedCall[];
  inputTokens: number;
  outputTokens: number;
}

type Fetch = (input: string, init: RequestInit) => Promise<Response>;
const realFetch: Fetch = (input, init) => fetch(input, init);
let fetchImpl: Fetch = realFetch;

/** Swap the transport (tests); no argument restores `fetch`. */
export function setModelFetch(f?: Fetch): void {
  fetchImpl = f ?? realFetch;
}

const TIMEOUT_MS = 120_000;

export function modelConfig(env: NodeJS.ProcessEnv = process.env): ModelConfig {
  const model = env.MCP_EVAL_MODEL?.trim();
  if (!model) {
    throw new Error("MCP_EVAL_MODEL is not set: name the model the eval harness drives (e.g. gpt-5.4-mini).");
  }
  const baseUrl = (env.MCP_EVAL_BASE_URL?.trim() || "https://api.openai.com/v1").replace(/\/+$/, "");
  const apiKey = env.MCP_EVAL_API_KEY?.trim() || env.OPENAI_API_KEY?.trim() || undefined;
  return { baseUrl, apiKey, model };
}

/** One chat-completions turn with the server's tools offered. */
export async function complete(cfg: ModelConfig, messages: unknown[], tools: unknown[]): Promise<Turn> {
  const headers: Record<string, string> = { "content-type": "application/json" };
  if (cfg.apiKey) headers.authorization = `Bearer ${cfg.apiKey}`;
  const body = JSON.stringify({
    model: cfg.model,
    messages,
    ...(tools.length > 0 ? { tools, tool_choice: "auto" } : {}),
  });
  let res: Response;
  try {
    res = await fetchImpl(`${cfg.baseUrl}/chat/completions`, {
      method: "POST",
      headers,
      body,
      signal: AbortSignal.timeout(TIMEOUT_MS),
    });
  } catch (e) {
    const why = e instanceof Error ? e.message : String(e);
    throw new Error(`could not reach the model endpoint ${cfg.baseUrl} (${why})`);
  }
  const text = await res.text();
  if (!res.ok) throw new Error(`the model endpoint answered ${res.status}: ${text.trim().slice(0, 300)}`);
  let parsed: ChatCompletion;
  try {
    parsed = JSON.parse(text) as ChatCompletion;
  } catch {
    throw new Error("the model endpoint's answer is not JSON");
  }
  const msg = parsed.choices?.[0]?.message ?? {};
  const calls = (msg.tool_calls ?? []).map((c, i) => ({
    id: c.id ?? `call_${i}`,
    name: c.function?.name ?? "",
    arguments: c.function?.arguments ?? "{}",
  }));
  return {
    content: typeof msg.content === "string" ? msg.content : "",
    calls,
    inputTokens: parsed.usage?.prompt_tokens ?? 0,
    outputTokens: parsed.usage?.completion_tokens ?? 0,
  };
}

interface ChatCompletion {
  choices?: {
    message?: {
      content?: string | null;
      tool_calls?: { id?: string; function?: { name?: string; arguments?: string } }[];
    };
  }[];
  usage?: { prompt_tokens?: number; completion_tokens?: number };
}
