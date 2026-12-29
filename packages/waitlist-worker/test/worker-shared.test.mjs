import { test } from "node:test";
import assert from "node:assert/strict";
import { allowOriginFor, corsHeaders, isLoopbackOrigin } from "../dist/cors.js";
import { clientIp, hitRateLimit } from "../dist/rate-limit.js";
import {
  confirmationIdempotencyKey,
  createWaitlistWorker,
  handleWaitlistCoordinatorRequest,
} from "../dist/index.js";

const HOUR = 60 * 60 * 1000;

function memoryKv() {
  const map = new Map();
  const puts = [];
  return {
    map,
    puts,
    async get(key) { return map.has(key) ? map.get(key) : null; },
    async put(key, value, options) { puts.push({ key, options }); map.set(key, value); },
  };
}

const APP = "https://app.example";
const policy = {
  isAllowed: (origin) => origin === APP,
  fallbackOrigin: APP,
  methods: "GET, OPTIONS",
  allowHeaders: "Content-Type",
};

test("an allowed origin is echoed back and a disallowed one gets the fallback", () => {
  assert.equal(allowOriginFor(APP, policy), APP);
  assert.equal(allowOriginFor("https://evil.example", policy), APP);
});

test("a missing origin gets the no-origin answer, or the fallback when none is set", () => {
  assert.equal(allowOriginFor(null, { ...policy, noOriginResponse: "*" }), "*");
  assert.equal(allowOriginFor(null, policy), APP);
  assert.equal(allowOriginFor("", { ...policy, noOriginResponse: "*" }), "*");
});

test("the policy's isAllowed is not asked about a missing origin", () => {
  let asked = false;
  allowOriginFor(null, { ...policy, isAllowed: () => { asked = true; return true; } });
  assert.equal(asked, false);
});

test("the CORS header set carries the host's methods and headers, a 86400 s max age by default, and Vary", () => {
  assert.deepEqual(corsHeaders(APP, policy), {
    "Access-Control-Allow-Origin": APP,
    "Access-Control-Allow-Methods": "GET, OPTIONS",
    "Access-Control-Allow-Headers": "Content-Type",
    "Access-Control-Max-Age": "86400",
    Vary: "Origin",
  });
  assert.equal(corsHeaders(APP, { ...policy, maxAgeSeconds: 600 })["Access-Control-Max-Age"], "600");
});

test("loopback origins are recognised on http and https only", () => {
  assert.equal(isLoopbackOrigin("http://localhost:1420"), true);
  assert.equal(isLoopbackOrigin("https://127.0.0.1"), true);
  assert.equal(isLoopbackOrigin("http://[::1]:8080"), true);
  assert.equal(isLoopbackOrigin("https://evil.example"), false);
  assert.equal(isLoopbackOrigin("ftp://localhost"), false);
  assert.equal(isLoopbackOrigin("not a url"), false);
});

test("the rate limit allows the limit inside the window and refuses the next hit", async () => {
  const kv = memoryKv();
  const first = await hitRateLimit(kv, "bucket", "subject", 2, HOUR, 1000);
  const second = await hitRateLimit(kv, "bucket", "subject", 2, HOUR, 1000);
  const third = await hitRateLimit(kv, "bucket", "subject", 2, HOUR, 1000);
  assert.deepEqual([first.ok, first.remaining], [true, 1]);
  assert.deepEqual([second.ok, second.remaining], [true, 0]);
  assert.equal(third.ok, false);
});

test("a count resets once the window has passed", async () => {
  const kv = memoryKv();
  await hitRateLimit(kv, "bucket", "subject", 1, HOUR, 1000);
  assert.equal((await hitRateLimit(kv, "bucket", "subject", 1, HOUR, 1000)).ok, false);
  assert.equal((await hitRateLimit(kv, "bucket", "subject", 1, HOUR, 1000 + HOUR + 1)).ok, true);
});

test("a subject is hashed into the key, so the raw subject never reaches the store", async () => {
  const kv = memoryKv();
  await hitRateLimit(kv, "bucket", "203.0.113.9", 5, HOUR, 1000);
  assert.equal(kv.map.size, 1);
  for (const key of kv.map.keys()) {
    assert.match(key, /^rate:bucket:[0-9a-f]{64}$/);
    assert.equal(key.includes("203.0.113.9"), false);
  }
});

test("a stored record that is not valid JSON counts as absent", async () => {
  const kv = memoryKv();
  await hitRateLimit(kv, "bucket", "subject", 3, HOUR, 1000);
  for (const key of kv.map.keys()) kv.map.set(key, "not json");
  const again = await hitRateLimit(kv, "bucket", "subject", 3, HOUR, 1000);
  assert.equal(again.remaining, 2);
});

test("the store expiry is never shorter than the 60 s KV minimum", async () => {
  const kv = memoryKv();
  await hitRateLimit(kv, "bucket", "subject", 3, 1000, 1000);
  assert.equal(kv.puts[0].options.expirationTtl, 60);
});

test("a store read failure rejects, so the caller decides whether the request fails", async () => {
  const kv = { get: async () => { throw new Error("kv down"); }, put: async () => {} };
  await assert.rejects(hitRateLimit(kv, "bucket", "subject", 3, HOUR, 1000), /kv down/);
});

test("the client address is the trimmed CF-Connecting-IP header, or unknown when absent", () => {
  const withHeader = new Request("https://x.example/", { headers: { "CF-Connecting-IP": " 203.0.113.9 " } });
  assert.equal(clientIp(withHeader), "203.0.113.9");
  assert.equal(clientIp(new Request("https://x.example/")), "unknown");
});

function waitlist(config = {}) {
  const waitlistKv = memoryKv();
  const rateKv = memoryKv();
  const pending = [];
  const worker = createWaitlistWorker({ allowedOrigins: ["https://site.example"], rateLimitPerHour: 1, ...config });
  const env = { WAITLIST: waitlistKv, RATELIMIT: rateKv };
  const ctx = { waitUntil: (promise) => pending.push(promise) };
  const post = (ip, body = { email: "reader@example.com" }) =>
    worker.fetch(
      new Request("https://x.example/waitlist", {
        method: "POST",
        headers: { "Content-Type": "application/json", "CF-Connecting-IP": ip, Origin: "https://site.example" },
        body: JSON.stringify(body),
      }),
      env,
      ctx,
    );
  return { worker, env, ctx, post, waitlistKv, pending };
}

test("the waitlist signs up a new email once and refuses the next request from the same address", async () => {
  const { post, waitlistKv, pending } = waitlist();
  const first = await post("203.0.113.9");
  assert.equal(first.status, 200);
  assert.deepEqual(await first.json(), { ok: true });
  const second = await post("203.0.113.9", { email: "other@example.com" });
  assert.equal(second.status, 429);
  assert.deepEqual(await second.json(), { error: "rate_limited" });
  const other = await post("198.51.100.7", { email: "other@example.com" });
  assert.equal(other.status, 200);
  assert.equal(waitlistKv.map.has("other@example.com"), true);
  await Promise.all(pending);
});

test("the waitlist refuses an invalid email and a non-POST method", async () => {
  const { post, worker, env, ctx } = waitlist({ rateLimitPerHour: 100 });
  const bad = await post("203.0.113.9", { email: "not-an-email" });
  assert.equal(bad.status, 400);
  assert.deepEqual(await bad.json(), { error: "invalid_email" });
  const get = await worker.fetch(new Request("https://x.example/waitlist", { method: "GET" }), env, ctx);
  assert.equal(get.status, 405);
});

test("a preflight from an allowed origin is echoed, and a foreign origin gets the first allowed origin", async () => {
  const { worker, env, ctx } = waitlist();
  const preflight = (origin) => worker.fetch(
    new Request("https://x.example/waitlist", { method: "OPTIONS", headers: { Origin: origin } }),
    env,
    ctx,
  );
  const allowed = await preflight("https://site.example");
  assert.equal(allowed.status, 204);
  assert.equal(allowed.headers.get("Access-Control-Allow-Origin"), "https://site.example");
  assert.equal(allowed.headers.get("Access-Control-Allow-Methods"), "POST, OPTIONS");
  const foreign = await preflight("https://evil.example");
  assert.equal(foreign.headers.get("Access-Control-Allow-Origin"), "https://site.example");
});

test("simultaneous signups and disjoint updates preserve every field and send at most one confirmation email", async () => {
  const map = new Map();
  const tick = () => new Promise((resolve) => setTimeout(resolve, 10));
  const delayedKv = {
    async get(key) {
      await tick();
      return map.has(key) ? map.get(key) : null;
    },
    async put(key, value) {
      await tick();
      map.set(key, value);
    },
  };
  const emailRequests = [];
  const worker = createWaitlistWorker({
    allowedOrigins: ["https://site.example"],
    detailFields: [
      { name: "current_tool", maxLength: 40 },
      { name: "team_size", maxLength: 20 },
    ],
    email: { from: "Product <hello@example.com>", subject: "Welcome", text: "t", html: "<p>h</p>" },
    fetch: async (_url, init) => {
      emailRequests.push(init?.headers ?? {});
      return new Response("{}", { status: 200 });
    },
  });
  const pending = [];
  const ctx = { waitUntil: (p) => void pending.push(p) };
  const env = { WAITLIST: delayedKv, RESEND_API_KEY: "test-key" };
  const post = (body) =>
    worker.fetch(
      new Request("https://x.example/waitlist", {
        method: "POST",
        headers: { Origin: "https://site.example", "Content-Type": "application/json", "CF-Connecting-IP": "203.0.113.5" },
        body: JSON.stringify(body),
      }),
      env,
      ctx,
    );

  const [r1, r2] = await Promise.all([
    post({ email: "User@Example.com", current_tool: "1password" }),
    post({ email: "user@example.com", team_size: "15" }),
  ]);
  await Promise.all(pending);
  const bodies = [await r1.json(), await r2.json()];
  assert.equal(bodies.filter((b) => !b.already_subscribed).length, 1);
  assert.equal(bodies.filter((b) => b.already_subscribed && b.updated).length, 1);
  assert.equal(emailRequests.length, 1);
  assert.equal(emailRequests[0]["Idempotency-Key"], await confirmationIdempotencyKey("user@example.com"));
  const stored = JSON.parse(map.get("user@example.com"));
  assert.equal(stored.current_tool, "1password");
  assert.equal(stored.team_size, "15");

  const [u1, u2] = await Promise.all([
    post({ email: "user@example.com", current_tool: "bitwarden" }),
    post({ email: "user@example.com", team_size: "42" }),
  ]);
  await Promise.all(pending);
  assert.deepEqual(await u1.json(), { ok: true, already_subscribed: true, updated: true });
  assert.deepEqual(await u2.json(), { ok: true, already_subscribed: true, updated: true });
  assert.equal(emailRequests.length, 1);
  const updated = JSON.parse(map.get("user@example.com"));
  assert.equal(updated.current_tool, "bitwarden");
  assert.equal(updated.team_size, "42");

  // Durable Object coordinator path with transactional storage.
  const mirror = memoryKv();
  const doMaps = new Map();
  const doQueues = new Map();
  const coordinator = {
    idFromName: (name) => name,
    get(id) {
      const name = String(id);
      let state = doMaps.get(name);
      if (!state) {
        const inner = new Map();
        state = {
          async get(k) {
            await tick();
            return inner.get(k);
          },
          async put(k, v) {
            await tick();
            inner.set(k, v);
          },
          async transaction(fn) {
            const prev = doQueues.get(name) ?? Promise.resolve();
            const next = prev.then(() => fn(state), () => fn(state));
            doQueues.set(name, next.then(() => undefined, () => undefined));
            return next;
          },
        };
        doMaps.set(name, state);
      }
      return {
        fetch: (input, init) => handleWaitlistCoordinatorRequest(state, new Request(input, init), mirror),
      };
    },
  };
  const doPending = [];
  const doEnv = { WAITLIST: mirror, WAITLIST_COORDINATOR: coordinator, RESEND_API_KEY: "test-key" };
  const postDo = (body) =>
    worker.fetch(
      new Request("https://x.example/waitlist", {
        method: "POST",
        headers: { Origin: "https://site.example", "Content-Type": "application/json", "CF-Connecting-IP": "203.0.113.6" },
        body: JSON.stringify(body),
      }),
      doEnv,
      { waitUntil: (p) => void doPending.push(p) },
    );
  const [d1, d2] = await Promise.all([
    postDo({ email: "Coord@Example.com", current_tool: "keepass" }),
    postDo({ email: "coord@example.com", team_size: "100" }),
  ]);
  await Promise.all(doPending);
  const doBodies = [await d1.json(), await d2.json()];
  assert.equal(doBodies.filter((b) => !b.already_subscribed).length, 1);
  assert.equal(doBodies.filter((b) => b.already_subscribed && b.updated).length, 1);
  assert.equal(emailRequests.length, 2);
  const doStored = JSON.parse(mirror.map.get("coord@example.com"));
  assert.equal(doStored.current_tool, "keepass");
  assert.equal(doStored.team_size, "100");
});
