// The eval harness as a LightTrack HTTP target: POST /eval with {input, expected?, system_prompt?}
// answers {output, usage}, where `output` is the transcript as JSON text. `expected` is ignored on
// purpose: the target contract sends the reference, and a harness that showed it to the model would
// be graded on the answer key. With LIGHTTRACK_HTTP_TARGET_SECRET set, a request must carry
// X-LightTrack-Signature: sha256=<HMAC of the body>, as lt-runner sends it.

import { createHmac, timingSafeEqual } from "node:crypto";
import { createServer, type IncomingMessage, type Server, type ServerResponse } from "node:http";

import { runCase } from "./harness.js";

const MAX_BODY = 1 << 20;

export function evalServer(env: NodeJS.ProcessEnv = process.env): Server {
  return createServer((req, res) => void handle(req, res, env));
}

/** Why the harness must not listen on `host`, if it must not: off loopback it needs the secret. */
export function refuseHost(host: string, env: NodeJS.ProcessEnv = process.env): string | undefined {
  const loopback = host === "127.0.0.1" || host === "::1" || host === "localhost";
  if (loopback || env.LIGHTTRACK_HTTP_TARGET_SECRET?.trim()) return undefined;
  return `refusing to listen on ${host}: every request spends model calls, so off loopback the harness needs LIGHTTRACK_HTTP_TARGET_SECRET`;
}

export function signature(secret: string, body: Buffer): string {
  return `sha256=${createHmac("sha256", secret).update(body).digest("hex")}`;
}

async function handle(req: IncomingMessage, res: ServerResponse, env: NodeJS.ProcessEnv): Promise<void> {
  const path = new URL(req.url ?? "/", "http://harness").pathname;
  if (req.method !== "POST" || path !== "/eval") return send(res, 404, { error: "POST /eval only" });
  let body: Buffer;
  try {
    body = await read(req);
  } catch {
    return send(res, 413, { error: `the body is over ${MAX_BODY} bytes` });
  }
  const secret = env.LIGHTTRACK_HTTP_TARGET_SECRET?.trim();
  if (secret && !matches(req.headers["x-lighttrack-signature"], signature(secret, body))) {
    return send(res, 401, { error: "missing or wrong X-LightTrack-Signature" });
  }
  let parsed: { input?: unknown; system_prompt?: unknown };
  try {
    parsed = JSON.parse(body.toString("utf8")) as typeof parsed;
  } catch {
    return send(res, 400, { error: "the body is not JSON" });
  }
  if (typeof parsed.input !== "string") return send(res, 400, { error: "`input` must be a string" });
  try {
    const systemPrompt = typeof parsed.system_prompt === "string" ? parsed.system_prompt : undefined;
    const r = await runCase(parsed.input, { systemPrompt, env });
    send(res, 200, { output: JSON.stringify(r.transcript), usage: r.usage });
  } catch (e) {
    send(res, 502, { error: e instanceof Error ? e.message : String(e) });
  }
}

function matches(header: string | string[] | undefined, want: string): boolean {
  const got = Buffer.from(typeof header === "string" ? header : "");
  const expected = Buffer.from(want);
  return got.length === expected.length && timingSafeEqual(got, expected);
}

function read(req: IncomingMessage): Promise<Buffer> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = [];
    let size = 0;
    req.on("data", (c: Buffer) => {
      size += c.length;
      if (size > MAX_BODY) {
        reject(new Error("too large"));
        req.destroy();
      } else chunks.push(c);
    });
    req.on("end", () => resolve(Buffer.concat(chunks)));
    req.on("error", reject);
  });
}

function send(res: ServerResponse, status: number, body: unknown): void {
  res.writeHead(status, { "content-type": "application/json" });
  res.end(JSON.stringify(body));
}
