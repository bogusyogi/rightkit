import { test } from "node:test";
import assert from "node:assert/strict";
import {
  buildCloudflareTokenTemplateUrl,
  CLOUDFLARE_SETUP_SCOPES,
  createCloudflareSetup,
  generatePkcePair,
  type CloudflareSetupOptions,
} from "./cloudflare-setup.js";

const ACCT = "03ae77ccd7a07bcbb2dcfde47fa7ba3a";
const DB_UUID = "11111111-2222-3333-4444-555555555555";

function memoryStorage() {
  const map = new Map<string, string>();
  return {
    getItem: (k: string) => map.get(k) ?? null,
    setItem: (k: string, v: string) => void map.set(k, v),
    removeItem: (k: string) => void map.delete(k),
  };
}

function makeFakeFetch(calls: Array<{ method: string; url: string; auth: string | null }>) {
  return async (input: string | URL | Request, init?: RequestInit): Promise<Response> => {
    const url = String(input);
    const method = (init?.method ?? "GET").toUpperCase();
    const headers = new Headers(init?.headers);
    calls.push({ method, url, auth: headers.get("authorization") });

    if (url === "https://dash.cloudflare.com/oauth2/token") {
      return new Response(JSON.stringify({ access_token: "cf-oauth-access-token-123" }), { status: 200 });
    }
    if (url.endsWith("/user/tokens/verify")) {
      return new Response(JSON.stringify({ success: true, result: { status: "active" } }), { status: 200 });
    }
    if (url.endsWith("/accounts")) {
      return new Response(JSON.stringify({ success: true, result: [{ id: ACCT, name: "Personal" }] }), { status: 200 });
    }
    if (url.endsWith(`/accounts/${ACCT}/workers/subdomain`)) {
      return new Response(JSON.stringify({ success: true, result: { subdomain: "alice" } }), { status: 200 });
    }
    if (url.endsWith(`/accounts/${ACCT}/d1/database`) && method === "GET") {
      return new Response(JSON.stringify({ success: true, result: [] }), { status: 200 });
    }
    if (url.endsWith(`/accounts/${ACCT}/d1/database`) && method === "POST") {
      return new Response(JSON.stringify({ success: true, result: { uuid: DB_UUID } }), { status: 200 });
    }
    if (url.endsWith(`/accounts/${ACCT}/d1/database/${DB_UUID}/query`)) {
      return new Response(JSON.stringify({ success: true, result: [] }), { status: 200 });
    }
    if (url.endsWith(`/accounts/${ACCT}/r2/buckets`) && method === "GET") {
      return new Response(JSON.stringify({ success: true, result: { buckets: [] } }), { status: 200 });
    }
    if (url.endsWith(`/accounts/${ACCT}/r2/buckets`) && method === "POST") {
      return new Response(JSON.stringify({ success: true, result: { name: "app-sync-blobs" } }), { status: 200 });
    }
    if (url.endsWith(`/accounts/${ACCT}/workers/scripts/app-sync`) && method === "PUT") {
      return new Response(JSON.stringify({ success: true, result: {} }), { status: 200 });
    }
    if (url.endsWith(`/accounts/${ACCT}/workers/scripts/app-sync/secrets`) && method === "PUT") {
      return new Response(JSON.stringify({ success: true, result: {} }), { status: 200 });
    }
    if (url.endsWith(`/accounts/${ACCT}/workers/scripts/app-sync/subdomain`) && method === "POST") {
      return new Response(JSON.stringify({ success: true, result: { enabled: true } }), { status: 200 });
    }
    if (url === "https://app-sync.alice.workers.dev/v2/sync/health") {
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    }
    return new Response(JSON.stringify({ success: false, errors: [{ message: `unexpected ${method} ${url}` }] }), { status: 404 });
  };
}

function baseOptions(overrides: Partial<CloudflareSetupOptions> = {}): CloudflareSetupOptions {
  return {
    oauthClientId: "test-client-id",
    redirectUri: "https://vault.example.test/callback",
    appId: "demo",
    webOrigin: "https://vault.example.test",
    workerName: "app-sync",
    databaseName: "app-sync-db",
    bucketName: "app-sync-blobs",
    migrations: ["CREATE TABLE t1 (id INTEGER);", "CREATE TABLE t2 (id INTEGER);"],
    loadWorkerBundle: async () => ({
      mainModule: "index.js",
      compatibilityDate: "2026-04-01",
      parts: [
        { name: "index.js", contentType: "application/javascript+module", content: new TextEncoder().encode("export default {};") },
        { name: "index_bg.wasm", contentType: "application/wasm", content: Uint8Array.from([0x00, 0x61, 0x73, 0x6d]) },
      ],
    }),
    storage: memoryStorage(),
    healthPollAttempts: 1,
    healthPollDelayMs: 0,
    ...overrides,
  };
}

test("generatePkcePair produces distinct verifier, S256 challenge, and state", async () => {
  const pair = await generatePkcePair();
  assert.ok(pair.verifier.length >= 43);
  assert.ok(pair.challenge.length >= 43);
  assert.notEqual(pair.verifier, pair.challenge);
  assert.ok(pair.state.length >= 30);
});

test("tokenTemplateUrl includes exact setup permissions", () => {
  const url = buildCloudflareTokenTemplateUrl("My Vault");
  assert.ok(url.startsWith("https://dash.cloudflare.com/profile/api-tokens?permissionGroupKeys="));
  assert.ok(url.includes("workers_scripts"));
  assert.ok(url.includes("d1"));
  assert.ok(url.includes("workers_r2"));
  assert.ok(url.includes("account_settings"));
});

test("OAuth PKCE flow redirects with S256 dot-delimited scopes, exchanges code, and provisions sync worker", async () => {
  const calls: Array<{ method: string; url: string; auth: string | null }> = [];
  let redirectedTo = "";
  const setup = createCloudflareSetup(
    baseOptions({
      fetchImpl: makeFakeFetch(calls),
      navigate: (u) => {
        redirectedTo = u;
      },
    }),
  );

  await setup.connect();
  assert.equal(setup.getState().step, "authorizing");
  const authUrl = new URL(redirectedTo);
  assert.equal(authUrl.origin, "https://dash.cloudflare.com");
  assert.equal(authUrl.pathname, "/oauth2/auth");
  assert.equal(authUrl.searchParams.get("code_challenge_method"), "S256");
  assert.equal(authUrl.searchParams.get("scope"), CLOUDFLARE_SETUP_SCOPES.join(" "));

  const state = authUrl.searchParams.get("state")!;
  const handled = await setup.finishCallback(`https://vault.example.test/callback?code=auth-code-1&state=${encodeURIComponent(state)}`);
  assert.equal(handled, true);
  assert.equal(setup.getState().step, "done");
  assert.equal(setup.getState().signInAddress, "https://app-sync.alice.workers.dev");
  assert.ok(calls.some((c) => c.url === "https://dash.cloudflare.com/oauth2/token"));
  assert.ok(calls.some((c) => c.url.endsWith(`/accounts/${ACCT}/workers/scripts/app-sync`)));
  assert.equal(calls.filter((c) => c.url.endsWith("/secrets")).length, 2);
});

test("connectWithToken verifies token first, provisions via same-origin relay, and reaches done", async () => {
  const calls: Array<{ method: string; url: string; auth: string | null }> = [];
  const setup = createCloudflareSetup(baseOptions({ fetchImpl: makeFakeFetch(calls) }));

  await setup.connectWithToken("pasted-user-cf-token-999");
  assert.equal(setup.getState().step, "done");
  assert.equal(setup.getState().signInAddress, "https://app-sync.alice.workers.dev");
  assert.equal(calls[0]?.url, "/api/cf-setup/user/tokens/verify");
  assert.equal(calls[0]?.auth, "Bearer pasted-user-cf-token-999");
});

test("rejects mismatched OAuth state without exchanging code", async () => {
  const calls: Array<{ method: string; url: string; auth: string | null }> = [];
  const setup = createCloudflareSetup(
    baseOptions({
      fetchImpl: makeFakeFetch(calls),
      navigate: () => {},
    }),
  );
  await setup.connect();
  await setup.finishCallback("https://vault.example.test/callback?code=abc&state=wrong-state");
  assert.equal(setup.getState().step, "failed");
  assert.equal(calls.length, 0);
});
