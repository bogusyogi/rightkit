// The synchronous fetch the sync core calls from the web worker. The core waits for each answer inside one call, so the
// request is a synchronous XMLHttpRequest, which only a worker may make. The path is limited to the two API versions and
// the answer must come from the configured origin, so a fault in the core cannot reach another server or path. Nothing
// here logs, and the bearer token is only ever written to the request header.
//
// An XMLHttpRequest follows redirects and cannot be told not to, so the origin check comes after the request. The app's
// content security policy must name the sync origin alone in `connect-src`: the browser applies it to every redirect.

/** One answer from the server. `body` is the raw bytes; `retryAfter` is the Retry-After header in whole seconds. */
export interface SyncReply {
  readonly status: number;
  readonly body: Uint8Array;
  readonly retryAfter?: number;
}

/** What the core calls, with a URL on the pinned origin. `null` means there was no answer at all. */
export type SyncFetch = (post: boolean, path: string, bearer: string | null, body: Uint8Array | null) => SyncReply | null;

/** The part of `XMLHttpRequest` this file uses. The browser's own class satisfies it. */
export interface SyncXhr {
  responseType: string;
  timeout: number;
  withCredentials: boolean;
  readonly status: number;
  readonly response: unknown;
  readonly responseURL: string;
  open(method: string, url: string, async: boolean): void;
  setRequestHeader(name: string, value: string): void;
  getResponseHeader(name: string): string | null;
  send(body: Uint8Array<ArrayBuffer> | null): void;
}

export type SyncXhrCtor = new () => SyncXhr;

/** The answer size ceiling. A larger body is refused, so one answer cannot fill the worker's memory. */
export const SYNC_MAX_ANSWER_BYTES = 32 * 1024 * 1024;

/** The request timeout, where the browser allows one on a synchronous request (workers do). */
export const SYNC_TIMEOUT_MS = 10_000;

const API_PATH = /^\/v[12]\//;

/**
 * The fetch for one origin (`https://host`). A path outside `/v1/` and `/v2/`, or one with `..`, a backslash or `//`, is
 * refused without a request. A failure, a refusal or an answer from another origin is `null`.
 *
 * A transient refusal (network failure / status 0 or HTTP 5xx, such as a cold-start worker limit) is retried at most
 * once; 2xx and 4xx responses are never retried here.
 */
export function createSyncFetch(origin: string, XhrCtor: SyncXhrCtor = XMLHttpRequest): SyncFetch {
  let base: string;
  try {
    base = new URL(origin).origin;
  } catch {
    return () => null;
  }

  function attempt(post: boolean, path: string, bearer: string | null, body: Uint8Array | null): { reply: SyncReply | null; retryable: boolean } {
    try {
      const xhr = new XhrCtor();
      xhr.open(post ? "POST" : "GET", base + path, false);
      xhr.withCredentials = false;
      xhr.responseType = "arraybuffer";
      try {
        xhr.timeout = SYNC_TIMEOUT_MS;
      } catch {
        // A window refuses a timeout on a synchronous request. The worker allows it.
      }
      if (bearer !== null) xhr.setRequestHeader("Authorization", `Bearer ${bearer}`);
      if (body !== null) xhr.setRequestHeader("Content-Type", "application/json");
      xhr.send(body === null ? null : new Uint8Array(body));
      if (xhr.status === 0) return { reply: null, retryable: true };
      if (new URL(xhr.responseURL).origin !== base) return { reply: null, retryable: false };
      const response = xhr.response;
      if (!(response instanceof ArrayBuffer) || response.byteLength > SYNC_MAX_ANSWER_BYTES) {
        return { reply: null, retryable: false };
      }
      // Retry-After is read as whole seconds only; an HTTP date is left out.
      const retry = xhr.getResponseHeader("Retry-After");
      const reply: SyncReply = {
        status: xhr.status,
        body: new Uint8Array(response),
        ...(retry !== null && /^\d+$/.test(retry) ? { retryAfter: Number(retry) } : {}),
      };
      return { reply, retryable: xhr.status >= 500 && xhr.status <= 599 };
    } catch {
      return { reply: null, retryable: true };
    }
  }

  return (post, target, bearer, body) => {
    // The core hands a whole URL built on its pinned origin; a bare API path is the same request.
    const path = target.startsWith(`${base}/`) ? target.slice(base.length) : target;
    if (!API_PATH.test(path) || path.includes("..") || path.includes("\\") || path.includes("//")) return null;
    const first = attempt(post, path, bearer, body);
    if (!first.retryable) return first.reply;
    return attempt(post, path, bearer, body).reply;
  };
}
