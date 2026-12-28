// Stateless same-origin Cloudflare setup relay for web vault onboarding.
//
// Cloudflare's management API (`api.cloudflare.com`) rejects browser CORS preflight (`OPTIONS` -> 400/405, zero
// `Access-Control-Allow-Origin`). This module implements a strict same-origin relay intended to run as a Pages Function
// or edge handler on the web app's own origin (`/api/cf-setup/*`):
// - Forwards ONLY to `https://api.cloudflare.com`, and ONLY the allowlisted single-owner resource-creation calls.
// - Never forwards D1 SQL (`/d1/database/.../query`) or Worker secrets (`.../secrets`); the sync Worker applies its own
//   migrations and generates/stores its own signing secret on first start.
// - Requires the caller's own `Authorization: Bearer ...` on every request; never adds credentials of its own.
// - Enforces same-origin requests (`Origin` + `Sec-Fetch-Site: same-origin`) and refuses every other site.
// - Rate limiting is enforced at the Cloudflare edge via a zone `http_ratelimit` rule (not isolate memory).
// - Stores nothing and logs nothing: no token, no account ID, no request body, no response body.

const CF_API_ORIGIN = "https://api.cloudflare.com";
const ACCOUNT_ID_RE = /^[0-9a-f]{32}$/;
const DEFAULT_WORKER_NAME_RE = /^[a-z0-9][a-z0-9-]{1,62}$/;
const FORWARDED_REQ_HEADERS = ["authorization", "content-type", "accept"] as const;

export interface CloudflareSetupRelayOptions {
  /** Path prefix on the web app origin. Default: `"/api/cf-setup"`. */
  readonly routePrefix?: string;
  /** Regex restricting allowed Worker script names (for example `/^app-sync(?:-[a-z0-9]{1,24})?$/`). */
  readonly workerNamePattern?: RegExp;
  /** Optional custom `fetch` implementation for tests. */
  readonly fetchImpl?: typeof fetch;
}

export interface MatchedSetupRoute {
  readonly method: string;
  readonly cfPath: string;
  readonly accountId: string | null;
}

interface RouteSpec {
  readonly method: string;
  readonly re: RegExp;
  readonly workerGroup?: number;
}

const ROUTE_SPECS: readonly RouteSpec[] = [
  // Token verification before starting setup
  { method: "GET", re: /^\/user\/tokens\/verify$/ },
  // Account discovery
  { method: "GET", re: /^\/accounts$/ },
  // workers.dev subdomain lookup
  { method: "GET", re: /^\/accounts\/([0-9a-f]{32})\/workers\/subdomain$/ },
  // D1 database discovery and creation (no SQL /query route)
  { method: "GET", re: /^\/accounts\/([0-9a-f]{32})\/d1\/database$/ },
  { method: "POST", re: /^\/accounts\/([0-9a-f]{32})\/d1\/database$/ },
  // R2 bucket discovery and creation
  { method: "GET", re: /^\/accounts\/([0-9a-f]{32})\/r2\/buckets$/ },
  { method: "POST", re: /^\/accounts\/([0-9a-f]{32})\/r2\/buckets$/ },
  // Sync Worker existence check, read-only settings/subdomain inspection, module upload, and workers.dev activation (no /secrets route)
  { method: "GET", re: /^\/accounts\/([0-9a-f]{32})\/workers\/scripts\/([a-z0-9][a-z0-9-]{1,62})$/, workerGroup: 2 },
  { method: "PUT", re: /^\/accounts\/([0-9a-f]{32})\/workers\/scripts\/([a-z0-9][a-z0-9-]{1,62})$/, workerGroup: 2 },
  {
    method: "GET",
    re: /^\/accounts\/([0-9a-f]{32})\/workers\/scripts\/([a-z0-9][a-z0-9-]{1,62})\/settings$/,
    workerGroup: 2,
  },
  {
    method: "GET",
    re: /^\/accounts\/([0-9a-f]{32})\/workers\/scripts\/([a-z0-9][a-z0-9-]{1,62})\/subdomain$/,
    workerGroup: 2,
  },
  {
    method: "POST",
    re: /^\/accounts\/([0-9a-f]{32})\/workers\/scripts\/([a-z0-9][a-z0-9-]{1,62})\/subdomain$/,
    workerGroup: 2,
  },
];

function refuse(status: number, code: string): Response {
  return new Response(JSON.stringify({ ok: false, error: code }), {
    status,
    headers: {
      "content-type": "application/json; charset=utf-8",
      "cache-control": "no-store",
      "x-content-type-options": "nosniff",
    },
  });
}

/**
 * Checks whether `(method, rawSubpath)` matches the strict single-owner setup allowlist.
 * Returns `null` for any disallowed method, path, SQL query, secret write, traversal, or invalid identifier.
 */
export function matchCloudflareSetupRoute(
  method: string,
  rawSubpath: string,
  workerNamePattern: RegExp = DEFAULT_WORKER_NAME_RE,
): MatchedSetupRoute | null {
  if (
    !rawSubpath.startsWith("/") ||
    rawSubpath.includes("..") ||
    rawSubpath.includes("//") ||
    rawSubpath.includes("\\") ||
    /%2f|%5c|%00|%2e/i.test(rawSubpath)
  ) {
    return null;
  }
  const upper = method.toUpperCase();
  for (const spec of ROUTE_SPECS) {
    if (spec.method !== upper) continue;
    const match = spec.re.exec(rawSubpath);
    if (!match) continue;
    const accountId = match[1] ?? null;
    if (accountId !== null && !ACCOUNT_ID_RE.test(accountId)) return null;
    if (spec.workerGroup !== undefined) {
      const workerName = match[spec.workerGroup] ?? "";
      if (!workerNamePattern.test(workerName)) return null;
    }
    return { method: upper, cfPath: `/client/v4${rawSubpath}`, accountId };
  }
  return null;
}

function isSameOriginAllowed(request: Request, url: URL): boolean {
  const fetchSite = request.headers.get("sec-fetch-site");
  if (fetchSite !== null && fetchSite !== "same-origin") return false;

  const origin = request.headers.get("origin");
  if (origin !== null) {
    return origin === url.origin;
  }
  return fetchSite === "same-origin";
}

/**
 * Builds a stateless same-origin Cloudflare setup relay handler (`(request: Request) => Promise<Response>`).
 * Stores nothing, logs nothing, never injects its own credentials, and enforces same-origin + strict allowlist.
 */
export function createCloudflareSetupRelay(
  options: CloudflareSetupRelayOptions = {},
): (request: Request) => Promise<Response> {
  const rawPrefix = (options.routePrefix ?? "/api/cf-setup").replace(/\/+$/, "");
  const workerNamePattern = options.workerNamePattern ?? DEFAULT_WORKER_NAME_RE;
  const fetchImpl = options.fetchImpl ?? fetch;

  return async (request: Request): Promise<Response> => {
    const url = new URL(request.url);
    if (!url.pathname.startsWith(`${rawPrefix}/`)) {
      return refuse(404, "not_found");
    }

    if (!isSameOriginAllowed(request, url)) {
      return refuse(403, "same_origin_required");
    }

    const subpath = url.pathname.slice(rawPrefix.length);
    const matched = matchCloudflareSetupRoute(request.method, subpath, workerNamePattern);
    if (!matched) {
      return refuse(403, "route_not_allowed");
    }

    if (url.search !== "") {
      const allowedQuery = matched.method === "GET" && matched.cfPath === "/client/v4/accounts";
      if (!allowedQuery) return refuse(403, "query_not_allowed");
      for (const key of url.searchParams.keys()) {
        if (key !== "page" && key !== "per_page") return refuse(403, "query_not_allowed");
      }
    }

    // Require the user's own Bearer token on every call; never add server-side credentials.
    const auth = request.headers.get("authorization");
    if (!auth || !auth.startsWith("Bearer ") || auth.slice(7).trim().length < 10) {
      return refuse(401, "bearer_required");
    }

    const upstreamHeaders = new Headers();
    for (const name of FORWARDED_REQ_HEADERS) {
      const val = request.headers.get(name);
      if (val) upstreamHeaders.set(name, val);
    }

    const targetUrl = `${CF_API_ORIGIN}${matched.cfPath}${url.search}`;
    const hasBody = matched.method !== "GET" && matched.method !== "HEAD";
    let upstreamRes: Response;
    try {
      upstreamRes = await fetchImpl(targetUrl, {
        method: matched.method,
        headers: upstreamHeaders,
        body: hasBody ? request.body : undefined,
        redirect: "error",
      });
    } catch {
      return refuse(502, "upstream_unreachable");
    }

    return new Response(upstreamRes.body, {
      status: upstreamRes.status,
      headers: {
        "content-type": upstreamRes.headers.get("content-type") || "application/json; charset=utf-8",
        "cache-control": "no-store",
        "x-content-type-options": "nosniff",
      },
    });
  };
}
