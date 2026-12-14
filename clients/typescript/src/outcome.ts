/**
 * The body of `POST /v1/outcomes` - what `LightTrack.outcome()` sends.
 *
 * An outcome is a neutral fact about an answer the app already served: a signal name (`merged`,
 * `sent_edited`, `labels_applied`) and an optional value, reported against the event or the trace.
 * It is not a verdict - whether a signal means "good" is a policy's decision on the server, which
 * is why the key an app ships with may report one.
 *
 * Kept apart from the client so the wire shape is a pure function: `clients/contract/fixtures/
 * outcomes.json` holds it to the same bodies and the same error keys in every language.
 */

export interface OutcomeOptions {
  /** The event the fact is about - the id passed to `track(..., { eventId })`. */
  eventId?: string;
  /** Or the whole trace. Exactly one of `eventId` / `traceId`. */
  traceId?: string;
  /** Any JSON detail. `undefined` / `null` mean "no value"; `0`, `false` and `""` are values. */
  value?: unknown;
  /** Who or what did it, when the app knows. Provenance only. */
  actor?: string;
  /** When it happened: an RFC3339 string or a `Date`. Defaults to the server's clock. */
  observedAt?: string | Date;
  /** Your own id, so a re-sent batch is a replay rather than a second row. Minted when omitted. */
  id?: string;
  /** Overrides the client's project. */
  project?: string;
}

export type OutcomeErrorKey = "subject_required" | "subject_ambiguous" | "signal_invalid";

/** An outcome that cannot be sent. `key` is the contract; the message is prose. */
export class OutcomeError extends Error {
  readonly key: OutcomeErrorKey;
  constructor(key: OutcomeErrorKey, message: string) {
    super(message);
    this.name = "OutcomeError";
    this.key = key;
  }
}

/** Build the wire body, or throw {@link OutcomeError}. `mintId` supplies the id when none is given. */
export function outcomeBody(signal: string, opts: OutcomeOptions, mintId: () => string): Record<string, unknown> {
  if (opts.eventId && opts.traceId) {
    throw new OutcomeError("subject_ambiguous", "an outcome is about one thing: pass eventId or traceId, not both");
  }
  if (!opts.eventId && !opts.traceId) {
    throw new OutcomeError("subject_required", "an outcome needs a subject: pass eventId or traceId");
  }
  const name = (signal ?? "").trim();
  if (!name || /\s/.test(name)) {
    throw new OutcomeError("signal_invalid", "signal must be one non-blank token, e.g. 'merged' or 'sent_edited'");
  }
  const body: Record<string, unknown> = {
    id: opts.id || mintId(),
    subject: opts.eventId ? `event:${opts.eventId}` : `trace:${opts.traceId}`,
    signal: name,
  };
  if (opts.project) body.project_id = opts.project;
  if (opts.value !== undefined && opts.value !== null) body.value = opts.value;
  if (opts.actor) body.actor = opts.actor;
  if (opts.observedAt !== undefined) {
    body.observed_at = opts.observedAt instanceof Date ? opts.observedAt.toISOString() : opts.observedAt;
  }
  return body;
}
