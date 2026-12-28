// The synchronous fetch against a double of XMLHttpRequest: the path and origin refusals, the size ceiling, the headers,
// the timeout and the Retry-After reading. No request leaves the test.
import { test } from "node:test";
import assert from "node:assert/strict";
import { createSyncFetch, SYNC_MAX_ANSWER_BYTES, SYNC_TIMEOUT_MS, type SyncXhrCtor } from "./sync-fetch.js";

const ORIGIN = "https://sync.example.test";

interface Answer {
  readonly status?: number;
  readonly response?: unknown;
  readonly responseURL?: string;
  readonly retryAfter?: string;
  readonly throws?: boolean;
}

interface Sent {
  readonly method: string;
  readonly url: string;
  readonly headers: Readonly<Record<string, string>>;
  readonly body: Uint8Array | null;
  readonly responseType: string;
  readonly timeout: number;
  readonly withCredentials: boolean;
}

/** A double of the synchronous XMLHttpRequest. It records each request and answers as it was told to. */
function xhrDouble(answer: Answer, sent: Sent[]): SyncXhrCtor {
  return class {
    responseType = "";
    timeout = 0;
    withCredentials = true;
    status = 0;
    response: unknown = null;
    responseURL = "";
    private method = "";
    private url = "";
    private headers: Record<string, string> = {};

    open(method: string, url: string, async: boolean): void {
      if (async) throw new Error("the request must be synchronous");
      this.method = method;
      this.url = url;
    }

    setRequestHeader(name: string, value: string): void {
      this.headers[name] = value;
    }

    getResponseHeader(name: string): string | null {
      return name === "Retry-After" ? (answer.retryAfter ?? null) : null;
    }

    send(body: Uint8Array | null): void {
      sent.push({
        method: this.method,
        url: this.url,
        headers: { ...this.headers },
        body,
        responseType: this.responseType,
        timeout: this.timeout,
        withCredentials: this.withCredentials,
      });
      if (answer.throws) throw new Error("the network is down");
      this.status = answer.status ?? 200;
      this.response = answer.response ?? new ArrayBuffer(0);
      this.responseURL = answer.responseURL ?? this.url;
    }
  };
}

test("a request goes to the origin with the bearer token and no credentials, and the bytes come back", () => {
  const sent: Sent[] = [];
  const fetch = createSyncFetch(ORIGIN, xhrDouble({ response: Uint8Array.from([9, 8]).buffer }, sent));
  const reply = fetch(true, "/v1/sync/pass", "synthetic-token", Uint8Array.from([1]));
  assert.equal(reply?.status, 200);
  assert.deepEqual([...(reply?.body ?? [])], [9, 8]);
  const request = sent[0];
  assert.equal(request?.method, "POST");
  assert.equal(request?.url, `${ORIGIN}/v1/sync/pass`);
  assert.equal(request?.headers["Authorization"], "Bearer synthetic-token");
  assert.equal(request?.headers["Content-Type"], "application/json");
  assert.equal(request?.withCredentials, false);
  assert.equal(request?.responseType, "arraybuffer");
  assert.equal(request?.timeout, SYNC_TIMEOUT_MS);
});

test("a GET to /v2/ carries no body and no bearer header when there is no token", () => {
  const sent: Sent[] = [];
  const fetch = createSyncFetch(ORIGIN, xhrDouble({}, sent));
  assert.notEqual(fetch(false, "/v2/recovery/bundle", null, null), null);
  assert.equal(sent[0]?.method, "GET");
  assert.equal(sent[0]?.body, null);
  assert.equal(sent[0]?.headers["Authorization"], undefined);
});

test("a path outside /v1/ and /v2/, or with .., a backslash or //, is refused without a request", () => {
  const sent: Sent[] = [];
  const fetch = createSyncFetch(ORIGIN, xhrDouble({}, sent));
  for (const path of ["/v3/sync", "v1/sync", "/v1/../admin", "/v1\\sync", "/v1//sync", "https://evil.example.test/v1/x", "/admin/v1/x"]) {
    assert.equal(fetch(false, path, null, null), null, path);
  }
  assert.equal(sent.length, 0);
});

test("an answer from another origin, or with no final URL, is refused", () => {
  const sent: Sent[] = [];
  const other = createSyncFetch(ORIGIN, xhrDouble({ responseURL: "https://evil.example.test/v1/sync/pass" }, sent));
  assert.equal(other(true, "/v1/sync/pass", null, null), null);
  const none = createSyncFetch(ORIGIN, xhrDouble({ responseURL: "" }, sent));
  assert.equal(none(true, "/v1/sync/pass", null, null), null);
});

test("a configured origin that is not a URL refuses every call without a request", () => {
  const sent: Sent[] = [];
  const fetch = createSyncFetch("not a url", xhrDouble({}, sent));
  assert.equal(fetch(false, "/v1/sync/pass", null, null), null);
  assert.equal(sent.length, 0);
});

test("an answer over 32 MiB is refused", () => {
  const fetch = createSyncFetch(ORIGIN, xhrDouble({ response: new ArrayBuffer(SYNC_MAX_ANSWER_BYTES + 1) }, []));
  assert.equal(fetch(false, "/v1/sync/pass", null, null), null);
});

test("a request that throws, or gets no status, is no answer", () => {
  assert.equal(createSyncFetch(ORIGIN, xhrDouble({ throws: true }, []))(false, "/v1/sync/pass", null, null), null);
  assert.equal(createSyncFetch(ORIGIN, xhrDouble({ status: 0 }, []))(false, "/v1/sync/pass", null, null), null);
});

test("Retry-After in whole seconds is passed on, and an HTTP date is left out", () => {
  const seconds = createSyncFetch(ORIGIN, xhrDouble({ status: 429, retryAfter: "7" }, []))(false, "/v1/sync/pass", null, null);
  assert.equal(seconds?.status, 429);
  assert.equal(seconds?.retryAfter, 7);
  const date = createSyncFetch(ORIGIN, xhrDouble({ retryAfter: "Wed, 21 Oct 2026 07:28:00 GMT" }, []))(false, "/v1/sync/pass", null, null);
  assert.equal(date?.retryAfter, undefined);
});

function xhrSequence(answers: readonly Answer[], sent: Sent[]): SyncXhrCtor {
  let idx = 0;
  return class {
    responseType = "";
    timeout = 0;
    withCredentials = true;
    status = 0;
    response: unknown = null;
    responseURL = "";
    private method = "";
    private url = "";
    private headers: Record<string, string> = {};
    private current: Answer = {};

    open(method: string, url: string, async: boolean): void {
      if (async) throw new Error("the request must be synchronous");
      this.method = method;
      this.url = url;
      this.current = answers[Math.min(idx++, answers.length - 1)] ?? {};
    }
    setRequestHeader(name: string, value: string): void {
      this.headers[name] = value;
    }
    getResponseHeader(name: string): string | null {
      return name === "Retry-After" ? (this.current.retryAfter ?? null) : null;
    }
    send(body: Uint8Array | null): void {
      sent.push({
        method: this.method,
        url: this.url,
        headers: { ...this.headers },
        body,
        responseType: this.responseType,
        timeout: this.timeout,
        withCredentials: this.withCredentials,
      });
      if (this.current.throws) throw new Error("transient network refusal");
      this.status = this.current.status ?? 200;
      this.response = this.current.response ?? new ArrayBuffer(0);
      this.responseURL = this.current.responseURL ?? this.url;
    }
  };
}

test("retries once on a 5xx or network refusal, stops after 1 retry, and never retries 4xx", () => {
  // 503 then 200 -> succeeds on retry
  const sent503: Sent[] = [];
  const r1 = createSyncFetch(ORIGIN, xhrSequence([{ status: 503 }, { status: 200, response: Uint8Array.from([7]).buffer }], sent503))(
    true,
    "/v2/sync/log/push",
    "tok",
    Uint8Array.from([1]),
  );
  assert.equal(r1?.status, 200);
  assert.deepEqual([...(r1?.body ?? [])], [7]);
  assert.equal(sent503.length, 2);

  // Network throw then 200 -> succeeds on retry
  const sentThrow: Sent[] = [];
  const r2 = createSyncFetch(ORIGIN, xhrSequence([{ throws: true }, { status: 200 }], sentThrow))(false, "/v2/sync/health", null, null);
  assert.equal(r2?.status, 200);
  assert.equal(sentThrow.length, 2);

  // Persistent 503 -> bounded at 2 total attempts (1 initial + 1 retry)
  const sentPersist: Sent[] = [];
  const r3 = createSyncFetch(ORIGIN, xhrSequence([{ status: 503 }, { status: 503 }, { status: 200 }], sentPersist))(
    true,
    "/v2/sync/log/push",
    "tok",
    Uint8Array.from([1]),
  );
  assert.equal(r3?.status, 503);
  assert.equal(sentPersist.length, 2);

  // 401 -> never retried here
  const sent401: Sent[] = [];
  const r4 = createSyncFetch(ORIGIN, xhrSequence([{ status: 401 }, { status: 200 }], sent401))(false, "/v2/sync/log", "tok", null);
  assert.equal(r4?.status, 401);
  assert.equal(sent401.length, 1);
});
