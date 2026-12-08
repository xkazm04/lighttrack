/**
 * What an event says about itself: provider spelling, which counts were measured, what failed.
 *
 * Pure functions shared (by contract fixture `normalization.json`) with the Python SDK. An SDK that
 * rewrites a provider string, defaults a missing token count to 0 or flattens an error to prose is
 * *inventing* data: the server cannot tell a measured zero from a count nobody saw. Each function
 * here keeps the original beside the normalized value instead of replacing it.
 */

// Spelling aliases for the three first-party providers. Anything else passes through VERBATIM: the
// provider is an open id the server keys prices, limit scopes and rollups on, not a closed enum.
// IDENTICAL in the Python SDK (asserted by clients/contract/fixtures/normalization.json).
export const PROVIDER_ALIASES: Record<string, string> = {
  openai: "openai", azure: "openai", azure_openai: "openai", oai: "openai",
  anthropic: "anthropic", claude: "anthropic",
  google: "google", gemini: "google", vertex: "google", vertexai: "google",
  "google-genai": "google", genai: "google",
};

/** Metadata keys the SDK adds. `lt_`-prefixed so they never collide with an app's own metadata. */
export const META_PROVIDER = "lt_provider";
export const META_USAGE_UNREPORTED = "lt_usage_unreported";
export const META_ERROR_TYPE = "lt_error_type";
export const META_ERROR_STATUS = "lt_error_status";

export function normProvider(p: unknown): string {
  const s = String(p).trim().toLowerCase();
  return Object.prototype.hasOwnProperty.call(PROVIDER_ALIASES, s) ? PROVIDER_ALIASES[s] : s;
}

/** The caller's own provider string when normalizing changed it, else undefined. */
export function originalProvider(p: unknown, normalized: string): string | undefined {
  const raw = String(p).trim();
  return raw && raw.toLowerCase() !== normalized ? raw : undefined;
}

/**
 * The wire `usage` object holding only what was MEASURED, and the names of what was not.
 *
 * `undefined` means "the SDK did not observe this", which is not 0: a count nobody saw is omitted
 * and named in `unreported` (written to `metadata.lt_usage_unreported`) so the server can tell it
 * from a real zero once it stores the difference. No measured field at all gives no usage object.
 */
export function usageBlock(
  input: number | null | undefined,
  output: number | null | undefined,
  cached: number | null | undefined,
  unknown = false,
): { usage?: Record<string, number>; unreported: string[] } {
  const usage: Record<string, number> = {};
  const unreported: string[] = [];
  if (input != null && !unknown) usage.input = Math.trunc(input);
  else unreported.push("input");
  if (output != null && !unknown) usage.output = Math.trunc(output);
  else unreported.push("output");
  if (cached != null && !unknown) usage.cached_input = Math.trunc(cached);
  return { usage: Object.keys(usage).length ? usage : undefined, unreported };
}

function statusOf(v: unknown): number | undefined {
  return typeof v === "number" && Number.isInteger(v) && v >= 100 && v <= 599 ? v : undefined;
}

/**
 * `{type, status?}`: the thrown value's class name and its HTTP status where one is exposed.
 * Probed in the same order as the Python SDK: `status_code`, `status`, `statusCode`, then the same
 * three on `.response` (the openai / anthropic / fetch-wrapper shape).
 */
export function errorFacts(err: unknown): { type: string; status?: number } {
  const e = err as any;
  const type: string =
    (e && typeof e === "object" && (e.constructor?.name || e.name)) || (err === null ? "null" : typeof err);
  for (const holder of [e, e?.response]) {
    if (holder == null || typeof holder !== "object") continue;
    for (const key of ["status_code", "status", "statusCode"]) {
      const st = statusOf(holder[key]);
      if (st !== undefined) return { type, status: st };
    }
  }
  return { type };
}
