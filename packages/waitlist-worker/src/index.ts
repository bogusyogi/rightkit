/**
 * Waitlist worker: captures email signups in a Cloudflare KV namespace and (optionally) sends a
 * confirmation email through Resend. KV is the source of truth; the email is best-effort and is
 * skipped when `RESEND_API_KEY` is not configured.
 *
 * Endpoint:  POST /waitlist (any path; the worker answers every POST on its route)
 * Body:      { "email": "user@example.com", "source"?: string, ...configured detail fields }
 * Response:  { "ok": true }                                             (new signup)
 *            { "ok": true, "already_subscribed": true }                 (duplicate)
 *            { "ok": true, "already_subscribed": true, "updated": true } (details saved on a duplicate)
 *            { "error": "invalid_email" | "rate_limited" | "invalid_json" | "method_not_allowed" | "server_error" }
 */
import { corsHeaders as sharedCorsHeaders } from "./cors.js";
import { hitRateLimit } from "./rate-limit.js";

const HOUR_MS = 60 * 60 * 1000;

/** The subset of the Workers KV API the worker uses. */
export interface KvStore {
  get(key: string): Promise<string | null>;
  put(key: string, value: string, options?: { expirationTtl?: number }): Promise<void>;
}

/** Minimal Durable Object transactional storage subset used by the per-email coordinator. */
export interface WaitlistDurableStorage {
  get<T = unknown>(key: string): Promise<T | undefined>;
  put<T = unknown>(key: string, value: T): Promise<void>;
  transaction<T>(closure: (txn: Pick<WaitlistDurableStorage, "get" | "put">) => Promise<T>): Promise<T>;
}

export interface WaitlistCoordinatorStub {
  fetch(input: RequestInfo | URL, init?: RequestInit): Promise<Response>;
}

export interface WaitlistCoordinatorNamespace {
  idFromName(name: string): unknown;
  get(id: unknown): WaitlistCoordinatorStub;
}

export interface WaitlistEnv {
  WAITLIST: KvStore;
  /** Optional Durable Object namespace keyed by normalized email for cross-isolate atomic updates. */
  WAITLIST_COORDINATOR?: WaitlistCoordinatorNamespace;
  RATELIMIT?: KvStore;
  RESEND_API_KEY?: string;
  /** When set, client IPs are stored as an HMAC with this secret; otherwise as a truncated SHA-256. */
  IP_HASH_SECRET?: string;
  /** "1" allows any `http://localhost:*` origin (local development). */
  CF_DEV?: string;
}

export interface WaitlistExecutionContext {
  waitUntil(promise: Promise<unknown>): void;
}

export interface WaitlistEmail {
  /** e.g. `"Product <hello@example.com>"`. */
  from: string;
  replyTo?: string;
  subject: string;
  text: string;
  html: string;
}

export interface WaitlistDetailField {
  /** JSON body field, stored under the same name. */
  name: string;
  maxLength: number;
}

export interface WaitlistConfig {
  /** Exact origins allowed by CORS. The first one is echoed for disallowed origins. */
  allowedOrigins: readonly string[];
  /** Optional free-text fields saved with the signup and merged into an existing one. */
  detailFields?: readonly WaitlistDetailField[];
  /** Store the body's `source` (trimmed to 40 chars, default `"site"`). Default true. */
  recordSource?: boolean;
  /** Requests per IP per hour before `rate_limited`. Default 10. Needs the `RATELIMIT` binding. */
  rateLimitPerHour?: number;
  /** Confirmation email; omit to never send one. */
  email?: WaitlistEmail;
  /** Resend endpoint (tests point it elsewhere). */
  resendUrl?: string;
  /** fetch used for Resend (tests inject one). */
  fetch?: typeof fetch;
}

export type WaitlistRecord = {
  email: string;
  signed_up_at: string;
  source?: string;
  country: string;
  user_agent: string;
  referrer: string;
  ip_hash: string;
  details_updated_at?: string;
  [detail: string]: string | undefined;
};

export function isValidEmail(s: unknown): s is string {
  if (typeof s !== "string") return false;
  const trimmed = s.trim();
  if (trimmed.length < 5 || trimmed.length > 254) return false;
  return /^[^\s@]+@[^\s@]+\.[^\s@]{2,}$/.test(trimmed);
}

export function isOriginAllowed(origin: string | null, config: WaitlistConfig, env: WaitlistEnv): boolean {
  if (!origin) return false;
  if (config.allowedOrigins.includes(origin)) return true;
  return env.CF_DEV === "1" && origin.startsWith("http://localhost:");
}

function corsHeaders(origin: string | null, config: WaitlistConfig, env: WaitlistEnv): Record<string, string> {
  return sharedCorsHeaders(origin, {
    isAllowed: (candidate) => isOriginAllowed(candidate, config, env),
    fallbackOrigin: config.allowedOrigins[0] ?? "",
    methods: "POST, OPTIONS",
    allowHeaders: "Content-Type",
  });
}

function cleanText(value: unknown, maxLength: number): string | undefined {
  if (typeof value !== "string") return undefined;
  const trimmed = value.trim();
  return trimmed ? trimmed.slice(0, maxLength) : undefined;
}

export async function hashIp(ip: string, secret?: string): Promise<string> {
  const encoder = new TextEncoder();
  let bytes: ArrayBuffer;
  if (secret) {
    const key = await crypto.subtle.importKey("raw", encoder.encode(secret), { name: "HMAC", hash: "SHA-256" }, false, [
      "sign",
    ]);
    bytes = await crypto.subtle.sign("HMAC", key, encoder.encode(ip));
  } else {
    bytes = await crypto.subtle.digest("SHA-256", encoder.encode(ip));
  }
  return Array.from(new Uint8Array(bytes))
    .slice(0, 8)
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
}

export async function confirmationIdempotencyKey(normalizedEmail: string): Promise<string> {
  const bytes = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(`waitlist-confirmation:${normalizedEmail}`));
  const hex = Array.from(new Uint8Array(bytes))
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
  return `waitlist-confirm-${hex}`;
}

interface WaitlistMutationInput {
  email: string;
  source?: string;
  country: string;
  user_agent: string;
  referrer: string;
  ip_hash: string;
  details: Record<string, string>;
}

interface WaitlistMutationOutcome {
  kind: "created" | "updated" | "duplicate";
  record: WaitlistRecord;
  sendConfirmation: boolean;
}

async function applyWaitlistMutation(
  readExisting: () => Promise<WaitlistRecord | null>,
  writeRecord: (record: WaitlistRecord) => Promise<void>,
  input: WaitlistMutationInput,
): Promise<WaitlistMutationOutcome> {
  const existing = await readExisting();
  if (existing) {
    if (Object.keys(input.details).length > 0) {
      const updated: WaitlistRecord = {
        ...existing,
        ...input.details,
        details_updated_at: new Date().toISOString(),
      };
      await writeRecord(updated);
      return { kind: "updated", record: updated, sendConfirmation: false };
    }
    return { kind: "duplicate", record: existing, sendConfirmation: false };
  }

  const record: WaitlistRecord = {
    email: input.email,
    signed_up_at: new Date().toISOString(),
    ...(input.source !== undefined ? { source: input.source } : {}),
    country: input.country,
    user_agent: input.user_agent,
    referrer: input.referrer,
    ip_hash: input.ip_hash,
    ...input.details,
  };
  await writeRecord(record);
  return { kind: "created", record, sendConfirmation: true };
}

/**
 * Handles one per-email Durable Object coordinator request inside `storage.transaction(...)`.
 * When `mirrorKv` is supplied, existing KV records are seeded on first access and committed
 * changes are mirrored back to KV in serialized order.
 */
export async function handleWaitlistCoordinatorRequest(
  storage: WaitlistDurableStorage,
  request: Request,
  mirrorKv?: KvStore,
): Promise<Response> {
  if (request.method !== "POST") {
    return new Response(JSON.stringify({ error: "method_not_allowed" }), {
      status: 405,
      headers: { "Content-Type": "application/json" },
    });
  }
  const input = (await request.json()) as WaitlistMutationInput;
  const outcome = await storage.transaction(async (txn) => {
    const readExisting = async (): Promise<WaitlistRecord | null> => {
      const stored = await txn.get<WaitlistRecord>("record");
      if (stored) return stored;
      if (mirrorKv) {
        const legacy = await mirrorKv.get(input.email);
        if (legacy) return JSON.parse(legacy) as WaitlistRecord;
      }
      return null;
    };
    const writeRecord = async (record: WaitlistRecord): Promise<void> => {
      await txn.put("record", record);
    };
    return applyWaitlistMutation(readExisting, writeRecord, input);
  });
  if (mirrorKv && outcome.kind !== "duplicate") {
    await mirrorKv.put(input.email, JSON.stringify(outcome.record));
  }
  return new Response(JSON.stringify(outcome), {
    status: 200,
    headers: { "Content-Type": "application/json" },
  });
}

const kvEmailQueues = new WeakMap<KvStore, Map<string, Promise<unknown>>>();

function serializeByEmail<T>(store: KvStore, normalizedEmail: string, work: () => Promise<T>): Promise<T> {
  let queues = kvEmailQueues.get(store);
  if (!queues) {
    queues = new Map<string, Promise<unknown>>();
    kvEmailQueues.set(store, queues);
  }
  const previous = queues.get(normalizedEmail) ?? Promise.resolve();
  const result = previous.then(work, work);
  const settled = result.then(
    () => undefined,
    () => undefined,
  );
  queues.set(normalizedEmail, settled);
  void settled.then(() => {
    if (queues?.get(normalizedEmail) === settled) {
      queues.delete(normalizedEmail);
    }
  });
  return result;
}

async function sendConfirmationEmail(config: WaitlistConfig, toEmail: string, apiKey?: string): Promise<void> {
  const email = config.email;
  if (!email || !apiKey) return;
  const doFetch = config.fetch ?? fetch;
  try {
    const idempotencyKey = await confirmationIdempotencyKey(toEmail);
    const res = await doFetch(config.resendUrl ?? "https://api.resend.com/emails", {
      method: "POST",
      headers: {
        Authorization: `Bearer ${apiKey}`,
        "Content-Type": "application/json",
        "Idempotency-Key": idempotencyKey,
      },
      body: JSON.stringify({
        from: email.from,
        to: [toEmail],
        ...(email.replyTo ? { reply_to: email.replyTo } : {}),
        subject: email.subject,
        html: email.html,
        text: email.text,
        tags: [{ name: "type", value: "waitlist_confirmation" }],
      }),
    });
    if (!res.ok) console.error(`Resend send failed: status=${res.status}`);
  } catch (err) {
    console.error(`Resend send threw: ${(err as Error).message}`);
  }
}

/** Builds the worker's `fetch` handler for one site. Export it as the worker's default. */
export function createWaitlistWorker(config: WaitlistConfig) {
  const limit = config.rateLimitPerHour ?? 10;
  const recordSource = config.recordSource ?? true;
  const handle = async (
    request: Request,
    env: WaitlistEnv,
    ctx: WaitlistExecutionContext,
    json: (body: unknown, status: number) => Response,
  ): Promise<Response> => {
    if (request.method === "OPTIONS") {
      return new Response(null, { status: 204, headers: corsHeaders(request.headers.get("Origin"), config, env) });
    }
    if (request.method !== "POST") return json({ error: "method_not_allowed" }, 405);

    const ip = request.headers.get("CF-Connecting-IP") || "unknown";
    const ipHash = await hashIp(ip, env.IP_HASH_SECRET);
    if (env.RATELIMIT) {
      try {
        // The subject is the IP hash, so the store key never carries the address or a plain hash of it.
        const hit = await hitRateLimit(env.RATELIMIT, "waitlist", ipHash, limit, HOUR_MS);
        if (!hit.ok) return json({ error: "rate_limited" }, 429);
      } catch (err) {
        // The limit is soft: a failing counter store must not lose a signup.
        console.error(`Rate limit store failed: ${(err as Error).message}`);
      }
    }
    let payload: Record<string, unknown>;
    try {
      payload = (await request.json()) as Record<string, unknown>;
    } catch {
      return json({ error: "invalid_json" }, 400);
    }
    if (!payload || typeof payload !== "object") return json({ error: "invalid_json" }, 400);
    if (!isValidEmail(payload.email)) return json({ error: "invalid_email" }, 400);
    const normalized = payload.email.trim().toLowerCase();

    const details: Record<string, string> = {};
    for (const field of config.detailFields ?? []) {
      const value = cleanText(payload[field.name], field.maxLength);
      if (value) details[field.name] = value;
    }

    const mutation: WaitlistMutationInput = {
      email: normalized,
      ...(recordSource ? { source: typeof payload.source === "string" ? payload.source.slice(0, 40) : "site" } : {}),
      country: request.headers.get("CF-IPCountry") || "unknown",
      user_agent: (request.headers.get("User-Agent") || "").slice(0, 200),
      referrer: (request.headers.get("Referer") || "").slice(0, 200),
      ip_hash: ipHash,
      details,
    };

    let outcome: WaitlistMutationOutcome;
    if (env.WAITLIST_COORDINATOR) {
      const stub = env.WAITLIST_COORDINATOR.get(env.WAITLIST_COORDINATOR.idFromName(normalized));
      const coordRes = await stub.fetch("https://waitlist-coordinator/mutate", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(mutation),
      });
      if (!coordRes.ok) {
        throw new Error(`Waitlist coordinator failed: status=${coordRes.status}`);
      }
      outcome = (await coordRes.json()) as WaitlistMutationOutcome;
    } else {
      outcome = await serializeByEmail(env.WAITLIST, normalized, () =>
        applyWaitlistMutation(
          async () => {
            const raw = await env.WAITLIST.get(normalized);
            return raw ? (JSON.parse(raw) as WaitlistRecord) : null;
          },
          async (record) => {
            await env.WAITLIST.put(normalized, JSON.stringify(record));
          },
          mutation,
        ),
      );
    }

    if (outcome.kind === "updated") {
      return json({ ok: true, already_subscribed: true, updated: true }, 200);
    }
    if (outcome.kind === "duplicate") {
      return json({ ok: true, already_subscribed: true }, 200);
    }
    if (outcome.sendConfirmation) {
      ctx.waitUntil(sendConfirmationEmail(config, normalized, env.RESEND_API_KEY));
    }
    return json({ ok: true }, 200);
  };
  return {
    async fetch(request: Request, env: WaitlistEnv, ctx: WaitlistExecutionContext): Promise<Response> {
      const json = (body: unknown, status: number) =>
        new Response(JSON.stringify(body), {
          status,
          headers: { "Content-Type": "application/json", ...corsHeaders(request.headers.get("Origin"), config, env) },
        });
      try {
        return await handle(request, env, ctx, json);
      } catch (err) {
        console.error(`Waitlist request failed: ${(err as Error).message}`);
        return json({ error: "server_error" }, 500);
      }
    },
  };
}
