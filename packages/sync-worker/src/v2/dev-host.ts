import { config, type Env } from '../env.js';
import { HttpError } from '../http.js';

/** Hosts a development signature override may serve from. WHATWG URLs keep the brackets of an IPv6 host. */
export const LOOPBACK_HOSTS: ReadonlySet<string> = new Set(['localhost', '127.0.0.1', '[::1]']);

/** True when the request URL names a loopback host. */
export function isLoopbackUrl(url: URL): boolean {
  return LOOPBACK_HOSTS.has(url.hostname.toLowerCase());
}

/**
 * REQUIRE_ED25519=false records v2 signatures without verifying them, which is for local development only. A v2
 * write addressed to any other host is refused before it reads a body, so the switch cannot reach a deployed account.
 * Reads and health stay available. Content-free: the refusal names the setting, never the host.
 */
export function assertDevWriteHost(env: Env, url: URL): void {
  if (config(env).requireEd25519) return;
  if (isLoopbackUrl(url)) return;
  throw new HttpError(
    503,
    'dev_signatures_refused',
    'REQUIRE_ED25519=false is for local development only; v2 writes are refused on this host',
  );
}
