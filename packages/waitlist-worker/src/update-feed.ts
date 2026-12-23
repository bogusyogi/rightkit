import { type CorsPolicy, corsHeaders } from "./cors.js";
import { clientIp, hitRateLimit, type RateLimitStore } from "./rate-limit.js";

/**
 * A thin proxy for an updater manifest that older installs still ask an app's own site for. The upstream API is
 * the licence authority; this code only limits checks per client, refuses a malformed `Authorization` and maps
 * the upstream answer to what the updater understands. It names no product: the host supplies the origins,
 * headers and upstream address.
 *
 * | Case | Answer |
 * |---|---|
 * | too many checks from one address | 429 |
 * | no `Authorization` (free install) | 204 |
 * | an `Authorization` that is not a bearer token | 401 |
 * | upstream 200 | 200 with the manifest |
 * | upstream 401, 403 | 401, 403 |
 * | any other upstream answer, or none | 204: no update |
 */
export interface UpdateFeedConfig {
  /** Origin policy and allowed request headers; the methods are this handler's own. */
  cors: Omit<CorsPolicy, "methods">;
  /** Headers sent to the upstream on every request, such as the app's name. */
  upstreamHeaders?: Record<string, string>;
  /** Request headers passed on to the upstream when present. */
  forwardHeaders?: readonly string[];
  /** Checks allowed per address in ten minutes. Default 120. */
  checksPerWindow?: number;
}

export interface UpdateFeedBinding {
  /** Holds the rate-limit counters only. */
  store: RateLimitStore;
  /** Origin of the upstream API, without a trailing slash. */
  apiOrigin: string;
}

export interface UpdateFeed {
  get(request: Request, binding: UpdateFeedBinding): Promise<Response>;
  options(request: Request): Response;
}

const METHODS = "GET, OPTIONS";
const DEFAULT_CHECKS = 120;
/** An updater target such as `darwin-aarch64`. */
const PLATFORM = /^[a-z0-9][a-z0-9_-]{0,63}$/i;

/** The upstream manifest address. `platform` is the only query parameter passed on. */
function manifestUrl(requestUrl: string, apiOrigin: string): string {
  const upstream = new URL("/releases/latest.json", apiOrigin);
  const platform = new URL(requestUrl).searchParams.get("platform");
  if (platform && PLATFORM.test(platform)) upstream.searchParams.set("platform", platform);
  return upstream.href;
}

export function createUpdateFeed(config: UpdateFeedConfig): UpdateFeed {
  const cors = (request: Request) =>
    corsHeaders(request.headers.get("Origin"), { ...config.cors, methods: METHODS });
  const noUpdate = (request: Request) => new Response(null, { status: 204, headers: cors(request) });
  const refuse = (request: Request, status: number, error: string) =>
    Response.json({ error }, { status, headers: cors(request) });

  return {
    options: noUpdate,
    async get(request, binding) {
      const limit = config.checksPerWindow ?? DEFAULT_CHECKS;
      if (!(await hitRateLimit(binding.store, "updates:ip", clientIp(request), limit)).ok) {
        return refuse(request, 429, "too many update checks");
      }

      const authorization = request.headers.get("Authorization");
      if (!authorization) return noUpdate(request);
      if (!/^Bearer\s+\S+$/i.test(authorization)) return refuse(request, 401, "license not recognized");

      const headers: Record<string, string> = { ...config.upstreamHeaders, Authorization: authorization };
      for (const name of config.forwardHeaders ?? []) {
        const value = request.headers.get(name);
        if (value) headers[name] = value;
      }

      let status: number;
      let manifest = "";
      try {
        // A redirect is not followed: it could carry the token to another host.
        const upstream = await fetch(manifestUrl(request.url, binding.apiOrigin), {
          headers,
          cache: "no-store",
          redirect: "manual",
        });
        status = upstream.status;
        if (status === 200) manifest = await upstream.text();
      } catch {
        return noUpdate(request); // The upstream could not be reached: the updater asks again later.
      }

      if (status === 200) {
        return new Response(manifest, {
          status,
          headers: { "Content-Type": "application/json", "Cache-Control": "no-store", ...cors(request) },
        });
      }
      if (status === 401) return refuse(request, status, "license not recognized");
      if (status === 403) return refuse(request, status, "update window expired");
      return noUpdate(request);
    },
  };
}
