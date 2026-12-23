import { afterEach, test } from "node:test";
import assert from "node:assert/strict";
import { createUpdateFeed } from "../dist/update-feed.js";

const SITE = "https://app.example";
const API = "https://api.example";
const FEED = "https://app.example/releases/latest.json";
const MANIFEST = '{"version":"1.2.3"}';
const realFetch = globalThis.fetch;

afterEach(() => {
  globalThis.fetch = realFetch;
});

/** Answers every upstream call with `answer` and records the calls. */
function upstream(answer) {
  const calls = [];
  globalThis.fetch = async (url, init) => {
    calls.push({ url: String(url), headers: init.headers, redirect: init.redirect });
    return answer();
  };
  return calls;
}

function feed(config = {}) {
  const map = new Map();
  const store = {
    get: async (key) => map.get(key) ?? null,
    put: async (key, value) => void map.set(key, value),
  };
  const handler = createUpdateFeed({
    cors: { isAllowed: (origin) => origin === SITE, fallbackOrigin: SITE, allowHeaders: "Authorization" },
    upstreamHeaders: { "X-App": "example" },
    forwardHeaders: ["X-Device"],
    ...config,
  });
  return {
    options: handler.options,
    get: (headers = {}, query = "") =>
      handler.get(new Request(FEED + query, { headers: { "CF-Connecting-IP": "203.0.113.9", ...headers } }), {
        store,
        apiOrigin: API,
      }),
  };
}

const TOKEN = { Authorization: "Bearer token-1" };

test("an install with no Authorization gets 204 and the upstream is not asked", async () => {
  const calls = upstream(() => new Response(MANIFEST));
  assert.equal((await feed().get()).status, 204);
  assert.equal(calls.length, 0);
});

test("a malformed Authorization gets 401 and the upstream is not asked", async () => {
  const calls = upstream(() => new Response(MANIFEST));
  for (const Authorization of ["Basic dXNlcjpwYXNz", "Bearer", "token-1", "Bearer one two"]) {
    const response = await feed().get({ Authorization });
    assert.equal(response.status, 401, Authorization);
    assert.deepEqual(await response.json(), { error: "license not recognized" });
  }
  assert.equal(calls.length, 0);
});

test("a token gets the upstream manifest unchanged, not cached", async () => {
  const calls = upstream(() => new Response(MANIFEST));
  const response = await feed().get({ ...TOKEN, "X-Device": "device-1", "X-Other": "no", Origin: SITE });
  assert.equal(response.status, 200);
  assert.equal(await response.text(), MANIFEST);
  assert.equal(response.headers.get("Content-Type"), "application/json");
  assert.equal(response.headers.get("Cache-Control"), "no-store");
  assert.equal(response.headers.get("Access-Control-Allow-Origin"), SITE);
  assert.deepEqual(calls, [
    {
      url: `${API}/releases/latest.json`,
      headers: { "X-App": "example", "X-Device": "device-1", Authorization: "Bearer token-1" },
      redirect: "manual",
    },
  ]);
});

test("only the platform is passed on from the query, once, and only when it looks like a target", async () => {
  const calls = upstream(() => new Response(MANIFEST));
  const queries = [
    "?platform=darwin-aarch64",
    "?platform=windows-x86_64&platform=darwin-aarch64&channel=beta",
    "?platform=..%2Fadmin%3Fx%3D1",
    "?platform=",
  ];
  for (const query of queries) await feed().get(TOKEN, query);
  assert.deepEqual(
    calls.map((call) => call.url),
    [
      `${API}/releases/latest.json?platform=darwin-aarch64`,
      `${API}/releases/latest.json?platform=windows-x86_64`,
      `${API}/releases/latest.json`,
      `${API}/releases/latest.json`,
    ],
  );
});

test("the upstream's refusals are passed on and anything else means no update", async () => {
  for (const [status, expected] of [[401, 401], [403, 403], [302, 204], [404, 204], [500, 204]]) {
    upstream(() => new Response("{}", { status }));
    assert.equal((await feed().get(TOKEN)).status, expected, `upstream ${status}`);
  }
  upstream(() => {
    throw new TypeError("network down");
  });
  assert.equal((await feed().get(TOKEN)).status, 204);
});

test("a client past the limit gets 429 and the upstream is not asked", async () => {
  const calls = upstream(() => new Response(MANIFEST));
  const limited = feed({ checksPerWindow: 1 });
  assert.equal((await limited.get(TOKEN)).status, 200);
  assert.equal((await limited.get(TOKEN)).status, 429);
  assert.equal(calls.length, 1);
  assert.equal((await limited.get({ ...TOKEN, "CF-Connecting-IP": "198.51.100.7" })).status, 200);
});

test("a preflight answers 204 with the methods, and a foreign or null origin is not echoed", () => {
  const { options } = feed();
  for (const origin of ["https://evil.example", "null"]) {
    const response = options(new Request(FEED, { method: "OPTIONS", headers: { Origin: origin } }));
    assert.equal(response.status, 204);
    assert.equal(response.headers.get("Access-Control-Allow-Methods"), "GET, OPTIONS");
    assert.equal(response.headers.get("Access-Control-Allow-Origin"), SITE);
  }
});
