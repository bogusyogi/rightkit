import { config, type Env } from '../env.js';

/**
 * CORS for the web vault. WEB_ORIGINS is an exact-match allowlist; without it, or for an origin not on it, no CORS
 * header is sent and the browser blocks the call. Only /v2 is covered. Never `*`, never credentials.
 */
export function corsHeaders(req: Request, env: Env): Record<string, string> | undefined {
  const origin = req.headers.get('origin');
  if (!origin || !config(env).webOrigins.has(origin)) return undefined;
  if (!new URL(req.url).pathname.startsWith('/v2/')) return undefined;
  return { 'access-control-allow-origin': origin, vary: 'Origin' };
}

/** The answer to an OPTIONS preflight from an allowed origin; undefined means route it as usual. */
export function preflight(cors: Record<string, string> | undefined): Response | undefined {
  if (!cors) return undefined;
  return new Response(null, {
    status: 204,
    headers: {
      ...cors,
      'access-control-allow-methods': 'GET, POST, DELETE',
      'access-control-allow-headers': 'authorization, content-type',
      'access-control-max-age': '600',
      'cache-control': 'no-store',
    },
  });
}
