import { config, type Env } from '../env.js';

/**
 * CORS for the web vault. WEB_ORIGINS is an exact-match allowlist of validated bare origins; in single-owner mode
 * only one exact `vault.` origin separate from the `api.` origin is permitted. Without a match, no
 * `Access-Control-Allow-Origin` header is sent and the browser blocks the call. Only `/v2/` is covered.
 * Never `*`, never reflects an arbitrary `Origin`, and never emits `Access-Control-Allow-Credentials` (bearer-only auth).
 */
export function corsHeaders(req: Request, env: Env): Record<string, string> | undefined {
  const reqUrl = new URL(req.url);
  if (!reqUrl.pathname.startsWith('/v2/')) return undefined;
  const cfg = config(env);
  if (cfg.webOrigins.size === 0) return undefined;
  const origin = req.headers.get('origin');
  if (!origin) return undefined;
  // Separate api. and vault. origins: never grant cross-origin CORS headers back to the API's own origin.
  if (origin === reqUrl.origin) return undefined;
  let allowed: string | undefined;
  for (const candidate of cfg.webOrigins) {
    if (candidate === origin) {
      allowed = candidate;
      break;
    }
  }
  if (allowed === undefined) return undefined;
  return { 'access-control-allow-origin': allowed, vary: 'Origin' };
}

/** True when a response should carry `Vary: Origin` so caches do not mix CORS answers across origins. */
export function shouldVaryOrigin(req: Request, env: Env): boolean {
  return new URL(req.url).pathname.startsWith('/v2/') && config(env).webOrigins.size > 0;
}

/** The answer to an OPTIONS preflight from an allowed origin; undefined means route it as usual. */
export function preflight(cors: Record<string, string> | undefined): Response | undefined {
  if (!cors) return undefined;
  return new Response(null, {
    status: 204,
    headers: {
      ...cors,
      'access-control-allow-methods': 'GET, POST, DELETE',
      'access-control-allow-headers': 'authorization, content-type, x-rightkit-sha256',
      'access-control-max-age': '600',
      'cache-control': 'no-store',
    },
  });
}
