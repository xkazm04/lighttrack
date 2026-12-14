// The upstream API client. Credentials come from the environment only: they are never logged,
// never echoed in an error, and never appear in a tool description.

import { AUTH, BASE_URL_ENV, DEFAULT_BASE_URL, type AuthScheme } from "./config.js";

/** An upstream failure, worded for the model that called the tool: what happened, what to do. */
export class UpstreamError extends Error {
  constructor(
    message: string,
    readonly status?: number,
  ) {
    super(message);
    this.name = "UpstreamError";
  }
}

export interface Call {
  method: string;
  /** The path template, e.g. `/pets/{petId}`. */
  path: string;
  pathParams?: Record<string, unknown>;
  query?: Record<string, unknown>;
  headers?: Record<string, unknown>;
  body?: Record<string, unknown>;
  /** Security scheme ids from `config.ts` the call needs. */
  auth?: string[];
}

export interface Answer {
  status: number;
  /** Parsed JSON, the raw text when it is not JSON, or `undefined` for an empty body. */
  body: unknown;
  headers: Headers;
}

type Fetch = (input: string, init: RequestInit) => Promise<Response>;
let fetchImpl: Fetch = (input, init) => fetch(input, init);

/** Swap the transport (tests). */
export function setFetch(f: Fetch): void {
  fetchImpl = f;
}

const TIMEOUT_MS = 30_000;

export function baseUrl(env: NodeJS.ProcessEnv = process.env): string {
  const url = (env[BASE_URL_ENV]?.trim() || DEFAULT_BASE_URL).replace(/\/+$/, "");
  if (!url) {
    throw new UpstreamError(`${BASE_URL_ENV} is not set and the plan named no base URL; set it and restart.`);
  }
  return url;
}

export async function call(c: Call): Promise<Answer> {
  const path = c.path.replace(/\{([^}]+)\}/g, (_, k: string) => {
    const v = c.pathParams?.[k];
    if (v === undefined || v === null || v === "") {
      throw new UpstreamError(`Missing required path parameter '${k}' for ${c.method} ${c.path}.`);
    }
    return encodeURIComponent(String(v));
  });
  const url = new URL(baseUrl() + path);
  for (const [k, v] of Object.entries(c.query ?? {})) {
    if (v === undefined || v === null) continue;
    for (const item of Array.isArray(v) ? v : [v]) url.searchParams.append(k, String(item));
  }
  const headers: Record<string, string> = { accept: "application/json" };
  for (const [k, v] of Object.entries(c.headers ?? {})) {
    if (v !== undefined && v !== null) headers[k] = String(v);
  }
  for (const id of c.auth ?? []) {
    const scheme = AUTH[id];
    if (scheme) applyAuth(scheme, headers, url);
  }
  const body = c.body ? JSON.stringify(dropUndefined(c.body)) : undefined;
  if (body !== undefined) headers["content-type"] = "application/json";

  let res: Response;
  try {
    res = await fetchImpl(url.toString(), {
      method: c.method,
      headers,
      body,
      signal: AbortSignal.timeout(TIMEOUT_MS),
    });
  } catch (e) {
    const why = e instanceof Error ? e.message : String(e);
    throw new UpstreamError(
      `Could not reach the API at ${url.origin} (${why}). Check ${BASE_URL_ENV} and the network, then retry.`,
    );
  }
  const text = await res.text();
  const parsed = parse(text);
  if (!res.ok) throw new UpstreamError(failure(c, res, text), res.status);
  return { status: res.status, body: parsed, headers: res.headers };
}

function applyAuth(s: AuthScheme, headers: Record<string, string>, url: URL): void {
  const secret = process.env[s.env]?.trim();
  if (!secret) {
    throw new UpstreamError(
      `${s.env} is not set. The server needs it to call the API; set it in the server's environment and restart.`,
    );
  }
  if (s.kind === "api_key" && s.in === "query" && s.name) url.searchParams.set(s.name, secret);
  else if (s.kind === "api_key" && s.name) headers[s.name.toLowerCase()] = secret;
  else if (s.kind === "http" && s.scheme === "basic") {
    headers.authorization = `Basic ${Buffer.from(secret).toString("base64")}`;
  } else headers.authorization = `Bearer ${secret}`;
}

function failure(c: Call, res: Response, text: string): string {
  const what = `${c.method} ${c.path} answered ${res.status} ${res.statusText}`.trim();
  const detail = text.trim().slice(0, 300);
  const said = detail ? `: ${detail}` : ".";
  if (res.status === 401 || res.status === 403) {
    return `${what}. The credential was refused; check the key the server was started with.`;
  }
  if (res.status === 404) return `${what}${said} Check the id or path arguments.`;
  if (res.status === 429) {
    const after = res.headers.get("retry-after");
    return `${what}: rate limited.${after ? ` Retry after ${after} seconds.` : " Retry later."}`;
  }
  if (res.status >= 500) return `${what}. The API failed; retry later.`;
  return `${what}${said} Fix the arguments and call again.`;
}

function parse(text: string): unknown {
  if (text.trim() === "") return undefined;
  try {
    return JSON.parse(text);
  } catch {
    return text;
  }
}

function dropUndefined(o: Record<string, unknown>): Record<string, unknown> {
  return Object.fromEntries(Object.entries(o).filter(([, v]) => v !== undefined));
}
