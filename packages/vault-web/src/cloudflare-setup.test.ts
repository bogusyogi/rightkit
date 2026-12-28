import { test } from "node:test";
import assert from "node:assert/strict";
import {
  buildCloudflareTokenTemplateUrl,
  CLOUDFLARE_SETUP_SCOPES,
  createCloudflareSetup,
  generatePkcePair,
  type CloudflareClaimContext,
  type CloudflareSetupOptions,
} from "./cloudflare-setup.js";

const ACCT = "03ae77ccd7a07bcbb2dcfde47fa7ba3a";
const ACCT_2 = "99999999999999999999999999999999";
const DB_UUID = "11111111-2222-3333-4444-555555555555";

function memoryStorage() {
  const map = new Map<string, string>();
  return {
    getItem: (k: string) => map.get(k) ?? null,
    setItem: (k: string, v: string) => void map.set(k, v),
    removeItem: (k: string) => void map.delete(k),
  };
}

interface FakeServerState {
  accounts?: Array<{ id: string; name: string }>;
  existingWorker?: boolean;
  failR2Once?: boolean;
  failTokenExchangeThrow?: boolean;
  dbCreated: boolean;
  appliedMigrations: Set<string>;
  executedCreateTables: string[];
  secrets: Record<string, string>;
  claimed: boolean;
  calls: Array<{ method: string; url: string; auth: string | null }>;
}

function makeFakeServer(overrides: Partial<FakeServerState> = {}): {
  server: FakeServerState;
  fetchImpl: typeof fetch;
} {
  const server: FakeServerState = {
    accounts: [{ id: ACCT, name: "Personal" }],
    existingWorker: false,
    failR2Once: false,
    failTokenExchangeThrow: false,
    dbCreated: false,
    appliedMigrations: new Set<string>(),
    executedCreateTables: [],
    secrets: {},
    claimed: false,
    calls: [],
    ...overrides,
  };

  const fetchImpl: typeof fetch = async (input, init) => {
    const url = String(input);
    const method = (init?.method ?? "GET").toUpperCase();
    const headers = new Headers(init?.headers);
    server.calls.push({ method, url, auth: headers.get("authorization") });

    if (url === "https://dash.cloudflare.com/oauth2/token") {
      if (server.failTokenExchangeThrow) throw new Error("network offline");
      return new Response(JSON.stringify({ access_token: "cf-oauth-access-token-123" }), { status: 200 });
    }
    if (url.endsWith("/user/tokens/verify")) {
      return new Response(JSON.stringify({ success: true, result: { status: "active" } }), { status: 200 });
    }
    if (url.endsWith("/accounts")) {
      return new Response(JSON.stringify({ success: true, result: server.accounts }), { status: 200 });
    }
    if (url.includes("/workers/scripts/app-sync") && method === "GET") {
      return server.existingWorker
        ? new Response(JSON.stringify({ success: true, result: { id: "app-sync" } }), { status: 200 })
        : new Response(JSON.stringify({ success: false, errors: [{ code: 10007, message: "script not found" }] }), { status: 404 });
    }
    if (url.endsWith("/workers/subdomain") && method === "GET") {
      return new Response(JSON.stringify({ success: true, result: { subdomain: "alice" } }), { status: 200 });
    }
    if (url.endsWith("/d1/database") && method === "GET") {
      return new Response(
        JSON.stringify({ success: true, result: server.dbCreated ? [{ uuid: DB_UUID, name: "app-sync-db" }] : [] }),
        { status: 200 },
      );
    }
    if (url.endsWith("/d1/database") && method === "POST") {
      server.dbCreated = true;
      return new Response(JSON.stringify({ success: true, result: { uuid: DB_UUID } }), { status: 200 });
    }
    if (url.endsWith(`/d1/database/${DB_UUID}/query`) && method === "POST") {
      const body = JSON.parse(String(init?.body ?? "{}")) as { sql?: string; params?: unknown[] };
      const sql = body.sql ?? "";
      if (sql.startsWith("CREATE TABLE IF NOT EXISTS _rk_setup_migrations")) {
        return new Response(JSON.stringify({ success: true, result: [{ results: [] }] }), { status: 200 });
      }
      if (sql.startsWith("SELECT id FROM _rk_setup_migrations")) {
        const rows = [...server.appliedMigrations].map((id) => ({ id }));
        return new Response(JSON.stringify({ success: true, result: [{ results: rows }] }), { status: 200 });
      }
      if (sql.startsWith("INSERT OR IGNORE INTO _rk_setup_migrations")) {
        server.appliedMigrations.add(String(body.params?.[0] ?? ""));
        return new Response(JSON.stringify({ success: true, result: [{ results: [] }] }), { status: 200 });
      }
      // Simulate real SQLite/D1 rejecting duplicate plain CREATE TABLE
      if (server.executedCreateTables.includes(sql)) {
        return new Response(
          JSON.stringify({ success: false, errors: [{ message: "table already exists" }] }),
          { status: 400 },
        );
      }
      server.executedCreateTables.push(sql);
      return new Response(JSON.stringify({ success: true, result: [{ results: [] }] }), { status: 200 });
    }
    if (url.endsWith("/r2/buckets") && method === "GET") {
      return new Response(JSON.stringify({ success: true, result: { buckets: [] } }), { status: 200 });
    }
    if (url.endsWith("/r2/buckets") && method === "POST") {
      if (server.failR2Once) {
        server.failR2Once = false;
        return new Response(
          JSON.stringify({ success: false, errors: [{ message: "Please enable R2 through the Cloudflare Dashboard." }] }),
          { status: 403 },
        );
      }
      return new Response(JSON.stringify({ success: true, result: { name: "app-sync-blobs" } }), { status: 200 });
    }
    if (url.endsWith("/workers/scripts/app-sync") && method === "PUT") {
      return new Response(JSON.stringify({ success: true, result: {} }), { status: 200 });
    }
    if (url.endsWith("/workers/scripts/app-sync/secrets") && method === "PUT") {
      const body = JSON.parse(String(init?.body ?? "{}")) as { name: string; text: string };
      server.secrets[body.name] = body.text;
      return new Response(JSON.stringify({ success: true, result: {} }), { status: 200 });
    }
    if (url.endsWith("/workers/scripts/app-sync/subdomain") && method === "POST") {
      return new Response(JSON.stringify({ success: true, result: { enabled: true } }), { status: 200 });
    }
    if (url === "https://app-sync.alice.workers.dev/v2/sync/health") {
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    }
    if (url === "https://app-sync.alice.workers.dev/v2/owner/claim" && method === "POST") {
      const expected = `Claim ${server.secrets["ENROLMENT_CLAIM_SECRET"] ?? ""}`;
      if (headers.get("authorization") === expected) {
        server.claimed = true;
        return new Response(JSON.stringify({ token: "claimed-device-jwt" }), { status: 201 });
      }
      return new Response(JSON.stringify({ error: { code: "claim_refused" } }), { status: 401 });
    }
    return new Response(JSON.stringify({ success: false, errors: [{ message: `unexpected ${method} ${url}` }] }), { status: 404 });
  };

  return { server, fetchImpl };
}

function baseOptions(
  fetchImpl: typeof fetch,
  overrides: Partial<CloudflareSetupOptions> = {},
): CloudflareSetupOptions {
  return {
    oauthClientId: "test-client-id",
    redirectUri: "https://vault.example.test/callback",
    appId: "demo",
    webOrigin: "https://vault.example.test",
    workerName: "app-sync",
    databaseName: "app-sync-db",
    bucketName: "app-sync-blobs",
    migrations: [
      { id: "0001_init.sql", sql: "CREATE TABLE t1 (id INTEGER);" },
      { id: "0002_log.sql", sql: "CREATE TABLE t2 (id INTEGER);" },
    ],
    loadWorkerBundle: async () => ({
      mainModule: "index.js",
      compatibilityDate: "2026-04-01",
      parts: [
        { name: "index.js", contentType: "application/javascript+module", content: new TextEncoder().encode("export default {};") },
        { name: "index_bg.wasm", contentType: "application/wasm", content: Uint8Array.from([0x00, 0x61, 0x73, 0x6d]) },
      ],
    }),
    onClaimReady: async ({ signInAddress, claimSecret }) => {
      const res = await fetchImpl(`${signInAddress}/v2/owner/claim`, {
        method: "POST",
        headers: { Authorization: `Claim ${claimSecret}` },
      });
      if (!res.ok) throw new Error("claim failed");
    },
    storage: memoryStorage(),
    healthPollAttempts: 1,
    healthPollDelayMs: 0,
    fetchImpl,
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

test("tokenTemplateUrl includes exact setup permissions and scopes omit offline_access", () => {
  const url = buildCloudflareTokenTemplateUrl("My Vault");
  assert.ok(url.startsWith("https://dash.cloudflare.com/profile/api-tokens?permissionGroupKeys="));
  assert.ok(url.includes("workers_scripts"));
  assert.ok(url.includes("d1"));
  assert.ok(url.includes("workers_r2"));
  assert.ok(url.includes("account_settings"));
  assert.equal(CLOUDFLARE_SETUP_SCOPES.includes("offline_access"), false);
});

test("OAuth PKCE flow hands claimSecret once to onClaimReady and completes owner claim", async () => {
  const { server, fetchImpl } = makeFakeServer();
  let redirectedTo = "";
  let receivedClaim: CloudflareClaimContext | null = null;
  const setup = createCloudflareSetup(
    baseOptions(fetchImpl, {
      navigate: (u) => {
        redirectedTo = u;
      },
      onClaimReady: async (ctx) => {
        receivedClaim = ctx;
        const res = await fetchImpl(`${ctx.signInAddress}/v2/owner/claim`, {
          method: "POST",
          headers: { Authorization: `Claim ${ctx.claimSecret}` },
        });
        assert.equal(res.status, 201);
      },
    }),
  );

  await setup.connect();
  const authUrl = new URL(redirectedTo);
  assert.equal(authUrl.searchParams.get("code_challenge_method"), "S256");
  assert.equal(authUrl.searchParams.get("scope"), CLOUDFLARE_SETUP_SCOPES.join(" "));

  const state = authUrl.searchParams.get("state")!;
  await setup.finishCallback(`https://vault.example.test/callback?code=auth-code-1&state=${encodeURIComponent(state)}`);

  assert.equal(setup.getState().step, "done");
  assert.equal(setup.getState().signInAddress, "https://app-sync.alice.workers.dev");
  assert.equal(server.claimed, true);
  assert.ok(receivedClaim !== null);
  assert.equal((receivedClaim as CloudflareClaimContext).claimSecret, server.secrets["ENROLMENT_CLAIM_SECRET"]);
  // Claim secret is never leaked into public state
  assert.equal(JSON.stringify(setup.getState()).includes(server.secrets["ENROLMENT_CLAIM_SECRET"]!), false);
});

test("re-running after an R2 failure skips already-applied D1 migrations and finishes", async () => {
  const { server, fetchImpl } = makeFakeServer({ failR2Once: true });
  const setup = createCloudflareSetup(baseOptions(fetchImpl));

  await setup.connectWithToken("pasted-user-cf-token-999");
  assert.equal(setup.getState().step, "failed");
  assert.match(setup.getState().error, /R2/);
  assert.equal(server.appliedMigrations.size, 2);

  // User enables R2 in dashboard and retries: must not fail on duplicate CREATE TABLE
  await setup.connectWithToken("pasted-user-cf-token-999");
  assert.equal(setup.getState().step, "done");
  assert.equal(server.claimed, true);
  assert.equal(server.executedCreateTables.length, 2);
});

test("refuses to overwrite an existing Worker or rotate its live secrets", async () => {
  const { server, fetchImpl } = makeFakeServer({ existingWorker: true });
  const setup = createCloudflareSetup(baseOptions(fetchImpl));

  await setup.connectWithToken("pasted-user-cf-token-999");
  assert.equal(setup.getState().step, "failed");
  assert.match(setup.getState().error, /already exists/);
  assert.equal(Object.keys(server.secrets).length, 0);
  assert.equal(server.calls.some((c) => c.method === "PUT" && c.url.includes("/workers/scripts/")), false);
});

test("pauses for account selection when multiple Cloudflare accounts exist and provisions chosen account", async () => {
  const { server, fetchImpl } = makeFakeServer({
    accounts: [
      { id: ACCT, name: "Work" },
      { id: ACCT_2, name: "Personal" },
    ],
  });
  const setup = createCloudflareSetup(baseOptions(fetchImpl));

  await setup.connectWithToken("pasted-user-cf-token-999");
  assert.equal(setup.getState().step, "choosing_account");
  assert.equal(setup.getState().busy, false);
  assert.equal(setup.getState().accounts.length, 2);
  assert.equal(server.dbCreated, false);

  await setup.selectAccount(ACCT_2);
  assert.equal(setup.getState().step, "done");
  assert.ok(server.calls.some((c) => c.url.includes(`/accounts/${ACCT_2}/d1/database`)));
  assert.equal(server.calls.some((c) => c.url.includes(`/accounts/${ACCT}/d1/database`)), false);
});

test("finishCallback transitions cleanly to failed when token exchange throws", async () => {
  const { fetchImpl } = makeFakeServer({ failTokenExchangeThrow: true });
  let redirectedTo = "";
  const setup = createCloudflareSetup(
    baseOptions(fetchImpl, {
      navigate: (u) => {
        redirectedTo = u;
      },
    }),
  );

  await setup.connect();
  const state = new URL(redirectedTo).searchParams.get("state")!;
  await setup.finishCallback(`https://vault.example.test/callback?code=abc&state=${encodeURIComponent(state)}`);
  assert.equal(setup.getState().step, "failed");
  assert.equal(setup.getState().busy, false);
  assert.match(setup.getState().error, /network offline/);
});
