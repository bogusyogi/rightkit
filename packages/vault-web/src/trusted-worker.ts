// Dedicated worker creation under strict Trusted Types (`require-trusted-types-for 'script'`). Chrome requires a
// `TrustedScriptURL` for `new Worker(...)`; this module creates one cached same-origin policy (`rightkit-worker`) once
// per `trustedTypes` factory so repeated worker starts (such as after lock/unlock, or for both the vault and enroll
// workers) never violate single-policy enforcement without `'allow-duplicates'`. When `trustedTypes` is absent
// (Safari, Firefox, Node), the same URL validation still runs before `new Worker(...)`.
//
// Bundler note (Vite): Vite only recognizes the literal `new Worker(new URL("./worker.ts", import.meta.url))` syntax,
// so passing `new URL("./worker.ts", import.meta.url)` to a wrapper emits raw uncompiled `.ts`. Vite callers MUST
// import a bundled worker URL string via `import workerUrl from "./worker.ts?worker&url"` and pass `workerUrl` to
// `createTrustedWorker(workerUrl, { type: "module" })`.

/** The Trusted Types policy name that `createTrustedWorker` registers. Pair with `strictStaticPolicy({ trustedTypes: [WORKER_TRUSTED_TYPE_POLICY] })`. */
export const WORKER_TRUSTED_TYPE_POLICY = "rightkit-worker";

interface TrustedScriptURL {
  toString(): string;
}

interface TrustedTypePolicy {
  createScriptURL(input: string): TrustedScriptURL;
}

interface TrustedTypePolicyFactory {
  createPolicy(
    name: string,
    rules: { createScriptURL(input: string): string },
  ): TrustedTypePolicy;
}

const policies = new WeakMap<TrustedTypePolicyFactory, TrustedTypePolicy>();

const RAW_TRAVERSAL_OR_ESCAPE = /(?:^|[/?#\\])\.\.(?:[/?#\\]|$)|\\|\0|%2e|%2f|%5c/i;

function pageOrigin(): string {
  const currentOrigin = globalThis.location?.origin;
  if (typeof currentOrigin !== "string" || currentOrigin === "" || currentOrigin === "null") {
    throw new TypeError("Cannot verify worker script origin without a page origin.");
  }
  return currentOrigin;
}

function validateWorkerUrl(url: URL, currentOrigin: string): URL {
  if (url.protocol !== "https:" && url.protocol !== "http:") {
    throw new TypeError(`Refused worker script URL with unsupported scheme ${JSON.stringify(url.protocol)}.`);
  }
  if (url.username !== "" || url.password !== "") {
    throw new TypeError("Refused worker script URL containing credentials.");
  }
  if (url.origin !== currentOrigin) {
    throw new TypeError("Refused cross-origin worker script URL.");
  }
  if (url.hash !== "") {
    throw new TypeError("Refused worker script URL containing a fragment.");
  }
  const pathname = url.pathname;
  if (!pathname.startsWith("/") || RAW_TRAVERSAL_OR_ESCAPE.test(pathname)) {
    throw new TypeError("Refused worker script URL with invalid path.");
  }
  if (!/\.(?:js|ts)$/.test(pathname)) {
    throw new TypeError("Refused worker script URL that does not end with .js or .ts.");
  }
  return url;
}

/**
 * Resolve and validate a worker script `URL` or URL string (such as a Vite `?worker&url` import) against
 * `globalThis.location.origin`. Refuses empty strings, scheme-relative URLs, raw/encoded traversal, non-http(s)
 * schemes, credentials, fragments, cross-origin URLs, and non-`.js`/`.ts` paths.
 */
function resolveWorkerUrl(input: URL | string): URL {
  const currentOrigin = pageOrigin();
  if (typeof input === "string") {
    if (input.length === 0 || input.startsWith("//") || RAW_TRAVERSAL_OR_ESCAPE.test(input)) {
      throw new TypeError("Refused worker script URL with invalid path.");
    }
    return validateWorkerUrl(new URL(input, currentOrigin), currentOrigin);
  }
  if (input instanceof URL) {
    return validateWorkerUrl(input, currentOrigin);
  }
  throw new TypeError("Worker script must be a URL or string.");
}

function getOrCreatePolicy(factory: TrustedTypePolicyFactory): TrustedTypePolicy {
  let policy = policies.get(factory);
  if (!policy) {
    policy = factory.createPolicy(WORKER_TRUSTED_TYPE_POLICY, {
      createScriptURL: (input: string) => resolveWorkerUrl(input).href,
    });
    policies.set(factory, policy);
  }
  return policy;
}

/**
 * Construct a dedicated `Worker` for a same-origin `.js`/`.ts` script URL (or Vite `?worker&url` string), wrapping it
 * in a `TrustedScriptURL` through the cached `rightkit-worker` Trusted Types policy when `globalThis.trustedTypes` is
 * present.
 *
 * Vite callers MUST pass a bundled worker URL imported via `import workerUrl from "./worker.ts?worker&url"`, never
 * `createTrustedWorker(new URL("./worker.ts", import.meta.url))` (which Vite does not transform as a worker entry).
 */
export function createTrustedWorker(url: URL | string, options?: WorkerOptions): Worker {
  const resolved = resolveWorkerUrl(url);
  const factory = (globalThis as { trustedTypes?: TrustedTypePolicyFactory }).trustedTypes;
  if (factory && typeof factory.createPolicy === "function") {
    const trustedUrl = getOrCreatePolicy(factory).createScriptURL(resolved.href);
    return new Worker(trustedUrl as unknown as URL, options);
  }
  return new Worker(resolved, options);
}
