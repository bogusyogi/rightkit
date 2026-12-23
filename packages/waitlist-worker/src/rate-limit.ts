/**
 * Approximate per-subject rate limit on a key-value store (Cloudflare KV). Shared by the RightKit worker code.
 * The caller names the bucket and the subject; the subject is hashed before it becomes a key.
 */
export interface RateLimitStore {
  get(key: string): Promise<string | null>;
  put(key: string, value: string, options?: { expirationTtl?: number }): Promise<void>;
}

const DEFAULT_WINDOW_MS = 10 * 60 * 1000;

type RateLimitState = {
  count: number;
  resetAt: number;
};

function nowMs(now?: number): number {
  return typeof now === "number" ? now : Date.now();
}

function parseState(raw: string | null, now: number): RateLimitState | null {
  if (!raw) return null;
  try {
    const parsed = JSON.parse(raw) as Partial<RateLimitState>;
    if (typeof parsed.count !== "number" || typeof parsed.resetAt !== "number") return null;
    if (parsed.resetAt <= now) return null;
    return { count: parsed.count, resetAt: parsed.resetAt };
  } catch {
    return null;
  }
}

async function hashSubject(subject: string): Promise<string> {
  const bytes = new TextEncoder().encode(subject);
  const digest = await crypto.subtle.digest("SHA-256", bytes);
  return Array.from(new Uint8Array(digest))
    .map((byte) => byte.toString(16).padStart(2, "0"))
    .join("");
}

/** The request's client address from `CF-Connecting-IP`, or `"unknown"` when the header is absent. */
export function clientIp(request: Request): string {
  return request.headers.get("CF-Connecting-IP")?.trim() || "unknown";
}

/**
 * Counts one hit for `subject` in `bucket` and refuses it once the count passes `limit` inside the window.
 * A store failure rejects; the caller decides whether that fails the request.
 */
export async function hitRateLimit(
  kv: RateLimitStore,
  bucket: string,
  subject: string,
  limit: number,
  windowMs = DEFAULT_WINDOW_MS,
  now?: number,
): Promise<{ ok: true; remaining: number; resetAt: number } | { ok: false; resetAt: number }> {
  const current = nowMs(now);
  const key = `rate:${bucket}:${await hashSubject(subject)}`;
  // Cloudflare KV has no atomic increment. This is an approximate edge throttle:
  // concurrent requests can under-count, but the protected endpoints also have
  // server-side validation and idempotency, so exact abuse accounting is not the security boundary.
  // The subject is hashed so license keys, activation tokens, and IPs are not copied into KV keys.
  const state = parseState(await kv.get(key), current);
  const resetAt = state?.resetAt ?? current + windowMs;
  const count = (state?.count ?? 0) + 1;
  // KV rejects expirationTtl below 60 s, and a rejected put would fail the whole request.
  await kv.put(key, JSON.stringify({ count, resetAt }), {
    expirationTtl: Math.max(60, Math.ceil((resetAt - current) / 1000)),
  });
  if (count > limit) return { ok: false, resetAt };
  return { ok: true, remaining: Math.max(0, limit - count), resetAt };
}
