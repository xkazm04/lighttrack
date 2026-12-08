/**
 * A key shipped to a browser is public.
 *
 * Anything a browser can send, every visitor can read out of the page source or the network tab, so
 * an API key held by a browser bundle is not a secret: it is a credential published to whoever
 * loads the page. What it is worth depends on its scopes (see the README): a key minted with
 * `scopes: ["ingest"]` can write events and enqueue relay tasks but cannot read stored prompts or
 * completions or change configuration; the legacy default (`["ingest","read"]`) can read the whole
 * project back, and a `manage` key can reconfigure it.
 *
 * This module detects that situation once and says so on `console.warn`. It is a nudge, never a
 * refusal: the SDK still sends. Silence it with `browserKeyWarning: false` once the key is
 * deliberately an ingest-only one.
 */

let warned = false;

/** Test hook: forget that the one-time warning was already printed. */
export function resetBrowserKeyWarning(): void {
  warned = false;
}

/**
 * Whether `g` looks like a browser page or a browser worker: a `window` with a `document`, or a
 * worker global scope. Node, Deno-without-DOM and edge runtimes are NOT browser contexts, because
 * their code is not delivered to visitors.
 */
export function isBrowserContext(g: any = globalThis): boolean {
  try {
    if (g?.window && g?.document && typeof g.document === "object") return true;
    const WGS = g?.WorkerGlobalScope;
    return typeof WGS === "function" && g?.self instanceof WGS;
  } catch {
    return false;
  }
}

export const BROWSER_KEY_MESSAGE =
  "[lighttrack] An API key is configured in a BROWSER context. Any key shipped to a browser is " +
  "public: every visitor can read it from the page or the network tab. A project key can write " +
  "events and enqueue relay tasks, and unless it was minted with scopes [\"ingest\"] it can also " +
  "read this project's stored prompts and completions. Mint an ingest-only key (POST " +
  "/v1/projects/:id/keys {\"scopes\": [\"ingest\"]}) for browser use, or send events from your " +
  "server instead. Silence this with browserKeyWarning: false once that is the case.";

/**
 * Print the browser-key warning at most once per page load. Returns whether it printed.
 * `enabled` is the config switch (default true); `g` and `warn` are injectable for tests.
 */
export function warnIfBrowserKey(
  apiKey: string | undefined,
  enabled: boolean | undefined,
  g: any = globalThis,
  warn: (m: string) => void = (m) => console.warn(m),
): boolean {
  if (warned || enabled === false || !apiKey || !isBrowserContext(g)) return false;
  warned = true;
  try {
    warn(BROWSER_KEY_MESSAGE);
  } catch {
    /* a diagnostic must never throw into the host app */
  }
  return true;
}
