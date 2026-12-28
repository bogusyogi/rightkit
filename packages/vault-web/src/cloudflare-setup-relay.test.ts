import { test } from "node:test";
import assert from "node:assert/strict";
import { createCloudflareSetupRelay, matchCloudflareSetupRoute } from "./cloudflare-setup-relay.js";

const ACCT = "03ae77ccd7a07bcbb2dcfde47fa7ba3a";
const DB_UUID = "11111111-2222-3333-4444-555555555555";
const BASE = "https://vault.example.test/api/cf-setup";
const WORKER_RE = /^app-sync(?:-[a-z0-9]{1,24})?$/;

test("allows only the exact setup methods and paths", () => {
  const allowed: ReadonlyArray<[string, string]> = [
    ["GET", "/user/tokens/verify"],
    ["GET", "/accounts"],
    ["GET", `/accounts/${ACCT}/workers/subdomain`],
    ["GET", `/accounts/${ACCT}/d1/database`],
    ["POST", `/accounts/${ACCT}/d1/database`],
    ["POST", `/accounts/${ACCT}/d1/database/${DB_UUID}/query`],
    ["GET", `/accounts/${ACCT}/r2/buckets`],
    ["POST", `/accounts/${ACCT}/r2/buckets`],
    ["GET", `/accounts/${ACCT}/workers/scripts/app-sync`],
    ["PUT", `/accounts/${ACCT}/workers/scripts/app-sync`],
    ["PUT", `/accounts/${ACCT}/workers/scripts/app-sync-home`],
    ["PUT", `/accounts/${ACCT}/workers/scripts/app-sync/secrets`],
    ["POST", `/accounts/${ACCT}/workers/scripts/app-sync/subdomain`],
  ];
  for (const [m, p] of allowed) {
    const matched = matchCloudflareSetupRoute(m, p, WORKER_RE);
    assert.ok(matched, `expected allowed: ${m} ${p}`);
    assert.equal(matched.cfPath, `/client/v4${p}`);
  }
});

test("refuses deletes, unrelated Cloudflare endpoints, traversal, and non-matching worker names", () => {
  const refused: ReadonlyArray<[string, string]> = [
    ["DELETE", `/accounts/${ACCT}/d1/database/${DB_UUID}`],
    ["DELETE", `/accounts/${ACCT}/r2/buckets/any-bucket`],
    ["DELETE", `/accounts/${ACCT}/workers/scripts/app-sync`],
    ["PUT", `/accounts/${ACCT}/workers/subdomain`],
    ["GET", "/zones"],
    ["POST", `/accounts/${ACCT}/oauth_clients`],
    ["PUT", `/accounts/${ACCT}/workers/scripts/other-worker`],
    ["GET", `/accounts/${ACCT}/billing/profile`],
    ["GET", `/accounts/${ACCT}/d1/../zones`],
    ["GET", `/accounts/${ACCT}/d1/%2e%2e/zones`],
    ["GET", `/accounts/${ACCT}/d1/%2f/database`],
    ["GET", "/accounts/not-hex/workers/subdomain"],
    ["POST", "/accounts"],
  ];
  for (const [m, p] of refused) {
    assert.equal(matchCloudflareSetupRoute(m, p, WORKER_RE), null, `expected refused: ${m} ${p}`);
  }
});

test("enforces same-origin, bearer token, query rules, and strips cookies", async () => {
  let seenUrl = "";
  const seen: { headers: Headers | null } = { headers: null };
  const relay = createCloudflareSetupRelay({
    workerNamePattern: WORKER_RE,
    fetchImpl: async (url, init) => {
      seenUrl = String(url);
      seen.headers = new Headers(init?.headers);
      return new Response(JSON.stringify({ success: true, result: [] }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    },
  });

  // Cross-origin Origin header refused
  assert.equal(
    (
      await relay(
        new Request(`${BASE}/accounts`, {
          headers: { origin: "https://evil.example", "sec-fetch-site": "same-origin", authorization: "Bearer token-123456" },
        }),
      )
    ).status,
    403,
  );

  // Cross-site Sec-Fetch-Site refused
  assert.equal(
    (
      await relay(
        new Request(`${BASE}/accounts`, {
          headers: { "sec-fetch-site": "cross-site", authorization: "Bearer token-123456" },
        }),
      )
    ).status,
    403,
  );

  // Missing Sec-Fetch-Site and Origin refused (cannot be used as open proxy via curl/script from elsewhere)
  assert.equal(
    (
      await relay(
        new Request(`${BASE}/accounts`, {
          headers: { authorization: "Bearer token-123456" },
        }),
      )
    ).status,
    403,
  );

  // Missing bearer refused (never adds credentials of its own)
  assert.equal(
    (
      await relay(
        new Request(`${BASE}/accounts`, {
          headers: { origin: "https://vault.example.test", "sec-fetch-site": "same-origin" },
        }),
      )
    ).status,
    401,
  );

  // Unexpected query string refused
  assert.equal(
    (
      await relay(
        new Request(`${BASE}/accounts/${ACCT}/d1/database?foo=bar`, {
          method: "POST",
          headers: { origin: "https://vault.example.test", "sec-fetch-site": "same-origin", authorization: "Bearer token-123456" },
        }),
      )
    ).status,
    403,
  );

  // Valid same-origin request forwards to api.cloudflare.com with cookies stripped and no-store response
  const okRes = await relay(
    new Request(`${BASE}/accounts`, {
      headers: {
        origin: "https://vault.example.test",
        "sec-fetch-site": "same-origin",
        authorization: "Bearer user-supplied-token",
        cookie: "session=must-not-forward",
        "x-extra": "drop-me",
      },
    }),
  );
  assert.equal(okRes.status, 200);
  assert.equal(okRes.headers.get("cache-control"), "no-store");
  assert.equal(seenUrl, "https://api.cloudflare.com/client/v4/accounts");
  assert.equal(seen.headers?.get("authorization"), "Bearer user-supplied-token");
  assert.equal(seen.headers?.get("cookie"), null);
  assert.equal(seen.headers?.get("x-extra"), null);
});

test("rate limits per caller and returns 429 with Retry-After", async () => {
  let clock = 10_000;
  const relay = createCloudflareSetupRelay({
    workerNamePattern: WORKER_RE,
    rateLimit: { maxRequests: 2, windowMs: 10_000 },
    now: () => clock,
    fetchImpl: async () => new Response(JSON.stringify({ success: true, result: [] }), { status: 200 }),
  });

  const makeReq = (ip: string) =>
    new Request(`${BASE}/accounts`, {
      headers: {
        origin: "https://vault.example.test",
        "sec-fetch-site": "same-origin",
        authorization: "Bearer user-supplied-token",
        "cf-connecting-ip": ip,
      },
    });

  assert.equal((await relay(makeReq("203.0.113.1"))).status, 200);
  assert.equal((await relay(makeReq("203.0.113.1"))).status, 200);
  const limited = await relay(makeReq("203.0.113.1"));
  assert.equal(limited.status, 429);
  assert.ok(Number(limited.headers.get("retry-after")) >= 1);

  // Another caller is unaffected
  assert.equal((await relay(makeReq("203.0.113.2"))).status, 200);

  // After window elapses, original caller is allowed again
  clock += 10_001;
  assert.equal((await relay(makeReq("203.0.113.1"))).status, 200);
});
