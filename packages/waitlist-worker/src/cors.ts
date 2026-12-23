/**
 * CORS answers shared by the RightKit worker code. The host supplies its own origin policy, methods and
 * request headers, so this file names no product, origin or header.
 */
export interface CorsPolicy {
  /** True for an Origin that may be echoed back. Not called for a missing Origin. */
  isAllowed(origin: string): boolean;
  /** Answered when the request's Origin is not allowed. */
  fallbackOrigin: string;
  /** Answered when the request has no Origin. Default: `fallbackOrigin`. */
  noOriginResponse?: string;
  /** Value of `Access-Control-Allow-Methods`. */
  methods: string;
  /** Value of `Access-Control-Allow-Headers`. */
  allowHeaders: string;
  /** Value of `Access-Control-Max-Age`, in seconds. Default 86400. */
  maxAgeSeconds?: number;
}

/** True for an http(s) origin on the loopback host (local development and desktop webviews). */
export function isLoopbackOrigin(origin: string): boolean {
  try {
    const url = new URL(origin);
    return (
      (url.protocol === "http:" || url.protocol === "https:") &&
      (url.hostname === "localhost" || url.hostname === "127.0.0.1" || url.hostname === "[::1]")
    );
  } catch {
    return false;
  }
}

/** The `Access-Control-Allow-Origin` value for a request's Origin under `policy`. */
export function allowOriginFor(origin: string | null, policy: CorsPolicy): string {
  if (!origin) return policy.noOriginResponse ?? policy.fallbackOrigin;
  return policy.isAllowed(origin) ? origin : policy.fallbackOrigin;
}

/** The CORS response headers for a request's Origin under `policy`. */
export function corsHeaders(origin: string | null, policy: CorsPolicy): Record<string, string> {
  return {
    "Access-Control-Allow-Origin": allowOriginFor(origin, policy),
    "Access-Control-Allow-Methods": policy.methods,
    "Access-Control-Allow-Headers": policy.allowHeaders,
    "Access-Control-Max-Age": String(policy.maxAgeSeconds ?? 86400),
    Vary: "Origin",
  };
}
