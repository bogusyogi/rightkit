import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import test from "node:test";
import {
  buildCloudflareTokenTemplateUrl,
  CLOUDFLARE_SETUP_SCOPES,
  createCloudflareSetup,
  generatePkcePair,
  verifyWorkerBundleHashes,
  type CloudflareOwnerClaimInput,
  type CloudflareWorkerBundle,
} from "./cloudflare-setup.js";

const ACCT = "a".repeat(32);
const ACCT_2 = "b".repeat(32);
const OWNER_KEY = "c".repeat(64);
const OWNER_CLAIM: CloudflareOwnerClaimInput = {
  ownerRootSignKey: OWNER_KEY,
  entryJson: JSON.stringify({ seq: 1, action: "Enroll", account: "acc_1", device: "dev_root", sign_key: OWNER_KEY }),
};

function sha256Hex(data: Uint8Array): string {
  return createHash("sha256").update(data).digest("hex");
}

function makeBundle(overrideHash?: string): CloudflareWorkerBundle {
  const js = new TextEncoder().encode("export default { fetch() { return new Response('ok'); } };");
  const wasm = new Uint8Array([0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00]);
  return {
    mainModule: "index.js",
    compatibilityDate: "2026-01-01",
    parts: [
      { name: "index.js", contentType: "application/javascript+module", content: js, sha256: overrideHash ?? sha256Hex(js) },
      { name: "index_bg.wasm", contentType: "application/wasm", content: wasm, sha256: sha256Hex(wasm) },
    ],
  };
}

function makeMemoryStorage(): Pick<Storage, "getItem" | "setItem" | "removeItem"> {
  const map = new Map<string, string>();
  return {
    getItem: (k) => map.get(k) ?? null,
    setItem: (k, v) => {
      map.set(k, v);
    },
    removeItem: (k) => {
      map.delete(k);
    },
  };
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

test("generatePkcePair produces RFC 7636 S256 verifier, challenge, and state", async () => {
  const pair = await generatePkcePair();
  assert.ok(pair.verifier.length >= 43);
  assert.ok(pair.challenge.length >= 43);
  assert.ok(pair.state.length >= 32);
  assert.notEqual(pair.verifier, pair.challenge);
});

test("buildCloudflareTokenTemplateUrl includes minimal permission groups", () => {
  const url = new URL(buildCloudflareTokenTemplateUrl("Ward Setup"));
  assert.equal(url.origin, "https://dash.cloudflare.com");
  assert.equal(url.pathname, "/profile/api-tokens");
  assert.equal(url.searchParams.get("name"), "Ward Setup");
  const perms = JSON.parse(url.searchParams.get("permissionGroupKeys") ?? "[]") as Array<{ key: string }>;
  assert.deepEqual(
    perms.map((p) => p.key),
    ["account_settings", "workers_scripts", "d1", "workers_r2"],
  );
  assert.ok(CLOUDFLARE_SETUP_SCOPES.includes("d1.write"));
});

test("verifyWorkerBundleHashes rejects tampered bytes and tampered manifest hashes against page-baked hashes", async () => {
  const valid = makeBundle();
  const baked: Record<string, string> = Object.fromEntries(valid.parts.map((p) => [p.name, p.sha256]));
  await verifyWorkerBundleHashes(valid, baked);
  await assert.rejects(
    () => verifyWorkerBundleHashes(makeBundle("0".repeat(64))),
    /integrity check failed/i,
  );
  // Attacker replaces BOTH part bytes and bundle.json hash -> page-baked hashes still refuse it.
  const evilBytes = new TextEncoder().encode("export default { fetch() { return new Response('evil'); } };");
  const tamperedBoth: CloudflareWorkerBundle = {
    ...valid,
    parts: [
      { name: "index.js", contentType: "application/javascript+module", content: evilBytes, sha256: sha256Hex(evilBytes) },
      valid.parts[1]!,
    ],
  };
  await assert.rejects(
    () => verifyWorkerBundleHashes(tamperedBoth, baked),
    /integrity check failed/i,
  );
});

test("two-phase OAuth PKCE callback survives reload, picks account, verifies hash, uploads OWNER_ROOT_SIGN_KEY, and runs owner claim last", async () => {
  const storage = makeMemoryStorage();
  let redirectedTo = "";
  const calls: Array<{ method: string; url: string }> = [];
  let uploadedMetadata = "";
  let claimedAddress = "";

  const fakeFetch: typeof fetch = async (input, init) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
    const method = (init?.method ?? "GET").toUpperCase();
    calls.push({ method, url });

    if (url === "https://dash.cloudflare.com/oauth2/token") {
      return jsonResponse({ access_token: "cf_oauth_token_1234567890" });
    }
    if (url === "/api/cf-setup/accounts" && method === "GET") {
      return jsonResponse({
        success: true,
        result: [
          { id: ACCT, name: "Personal Account" },
          { id: ACCT_2, name: "Work Account" },
        ],
      });
    }
    if (url === `/api/cf-setup/accounts/${ACCT_2}/workers/scripts/ward-sync` && method === "GET") {
      return jsonResponse({ success: false, errors: [{ code: 10007, message: "script not found" }] }, 404);
    }
    if (url === `/api/cf-setup/accounts/${ACCT_2}/workers/subdomain`) {
      return jsonResponse({ success: true, result: { subdomain: "work-sub" } });
    }
    if (url === `/api/cf-setup/accounts/${ACCT_2}/d1/database` && method === "GET") {
      return jsonResponse({ success: true, result: [] });
    }
    if (url === `/api/cf-setup/accounts/${ACCT_2}/d1/database` && method === "POST") {
      return jsonResponse({ success: true, result: { uuid: "11111111-2222-3333-4444-555555555555" } });
    }
    if (url === `/api/cf-setup/accounts/${ACCT_2}/r2/buckets` && method === "GET") {
      return jsonResponse({ success: true, result: { buckets: [] } });
    }
    if (url === `/api/cf-setup/accounts/${ACCT_2}/r2/buckets` && method === "POST") {
      return jsonResponse({ success: true, result: { name: "ward-sync-blobs" } });
    }
    if (url === `/api/cf-setup/accounts/${ACCT_2}/workers/scripts/ward-sync` && method === "PUT") {
      const form = init?.body as FormData;
      const metaBlob = form.get("metadata") as Blob;
      uploadedMetadata = await metaBlob.text();
      return jsonResponse({ success: true, result: { id: "ward-sync" } });
    }
    if (url === `/api/cf-setup/accounts/${ACCT_2}/workers/scripts/ward-sync/subdomain` && method === "POST") {
      return jsonResponse({ success: true, result: { enabled: true } });
    }
    if (url === "https://ward-sync.work-sub.workers.dev/v2/sync/health") {
      return jsonResponse({ ok: true, protocol: "rightkit-sync-v2/1", claimed: false });
    }
    if (url === "https://ward-sync.work-sub.workers.dev/v2/owner/claim" && method === "POST") {
      const body = JSON.parse(String(init?.body ?? "{}")) as { app?: string; entry?: { sign_key?: string } };
      assert.equal(body.app, "ward");
      assert.equal(body.entry?.sign_key, OWNER_KEY);
      return jsonResponse({ outcome: "claimed", app: "ward", account: "acc_1", device: "dev_root" }, 201);
    }
    return jsonResponse({ success: false, errors: [{ message: `unexpected ${method} ${url}` }] }, 500);
  };

  // Phase 1 instance starts OAuth and redirects.
  const beforeReload = createCloudflareSetup({
    oauthClientId: "client_test_123",
    redirectUri: "https://ward.orthiclabs.com/setup",
    appId: "ward",
    webOrigin: "https://ward.orthiclabs.com",
    workerName: "ward-sync",
    databaseName: "ward-sync-db",
    bucketName: "ward-sync-blobs",
    loadWorkerBundle: async () => makeBundle(),
    fetchImpl: fakeFetch,
    navigate: (u) => {
      redirectedTo = u;
    },
    storage,
    healthPollDelayMs: 0,
  });

  await beforeReload.connect();
  const authUrl = new URL(redirectedTo);
  assert.equal(authUrl.origin, "https://dash.cloudflare.com");
  const csrf = authUrl.searchParams.get("state")!;

  // Simulate full page reload: a brand new controller instance reads PKCE from sessionStorage.
  const afterReload = createCloudflareSetup({
    oauthClientId: "client_test_123",
    redirectUri: "https://ward.orthiclabs.com/setup",
    appId: "ward",
    webOrigin: "https://ward.orthiclabs.com",
    workerName: "ward-sync",
    databaseName: "ward-sync-db",
    bucketName: "ward-sync-blobs",
    loadWorkerBundle: async () => makeBundle(),
    onClaimed: async (addr) => {
      claimedAddress = addr;
    },
    fetchImpl: fakeFetch,
    storage,
    healthPollDelayMs: 0,
  });

  const callbackUrl = `https://ward.orthiclabs.com/setup?code=auth_code_xyz&state=${encodeURIComponent(csrf)}`;
  assert.equal(afterReload.hasPendingCallback(callbackUrl), true);
  assert.equal(await afterReload.finishCallback(callbackUrl), true);
  assert.equal(afterReload.getState().step, "choosing_account");
  assert.equal(afterReload.getState().accounts.length, 2);

  await afterReload.selectAccount(ACCT_2);
  assert.equal(afterReload.getState().step, "connected");
  assert.equal(afterReload.getState().selectedAccountName, "Work Account");

  // Phase 2: vault core prepared the Rust root key, now provision and claim.
  const addr = await afterReload.provisionAndClaim(OWNER_CLAIM);
  assert.equal(addr, "https://ward-sync.work-sub.workers.dev");
  assert.equal(claimedAddress, "https://ward-sync.work-sub.workers.dev");
  assert.equal(afterReload.getState().step, "done");

  // Verify zero SQL /query and zero /secrets calls crossed the relay.
  assert.equal(calls.some((c) => c.url.includes("/query")), false);
  assert.equal(calls.some((c) => c.url.includes("/secrets")), false);

  // Verify OWNER_ROOT_SIGN_KEY binding was uploaded as plain_text.
  const meta = JSON.parse(uploadedMetadata) as { bindings: Array<{ name: string; type: string; text?: string }> };
  const keyBinding = meta.bindings.find((b) => b.name === "OWNER_ROOT_SIGN_KEY");
  assert.deepEqual(keyBinding, { type: "plain_text", name: "OWNER_ROOT_SIGN_KEY", text: OWNER_KEY });

  // Verify POST /v2/owner/claim was the last setup call, followed only by OAuth token revocation.
  const claimCall = calls[calls.length - 2]!;
  assert.equal(claimCall.method, "POST");
  assert.equal(claimCall.url, "https://ward-sync.work-sub.workers.dev/v2/owner/claim");
  const revokeCall = calls[calls.length - 1]!;
  assert.equal(revokeCall.method, "POST");
  assert.equal(revokeCall.url, "https://dash.cloudflare.com/oauth2/revoke");
});

test("provisionAndClaim refuses tampered Worker bundle BEFORE uploading anything", async () => {
  const calls: string[] = [];
  const fakeFetch: typeof fetch = async (input, init) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
    const method = (init?.method ?? "GET").toUpperCase();
    calls.push(`${method} ${url}`);
    if (url === "/api/cf-setup/user/tokens/verify") return jsonResponse({ success: true, result: { status: "active" } });
    if (url === "/api/cf-setup/accounts") return jsonResponse({ success: true, result: [{ id: ACCT, name: "Solo" }] });
    if (url.endsWith("/workers/scripts/ward-sync") && method === "GET") return jsonResponse({ success: false }, 404);
    if (url.endsWith("/workers/subdomain")) return jsonResponse({ success: true, result: { subdomain: "solo" } });
    return jsonResponse({ success: false }, 500);
  };

  const setup = createCloudflareSetup({
    oauthClientId: "",
    redirectUri: "https://ward.orthiclabs.com/setup",
    appId: "ward",
    webOrigin: "https://ward.orthiclabs.com",
    workerName: "ward-sync",
    databaseName: "ward-sync-db",
    bucketName: "ward-sync-blobs",
    loadWorkerBundle: async () => makeBundle("f".repeat(64)),
    fetchImpl: fakeFetch,
    healthPollDelayMs: 0,
  });

  await setup.connectWithToken("cf_valid_token_1234567890");
  assert.equal(setup.getState().step, "connected");
  await assert.rejects(() => setup.provisionAndClaim(OWNER_CLAIM), /integrity check failed/i);
  assert.equal(setup.getState().step, "failed");
  assert.equal(calls.some((c) => c.startsWith("PUT ") || c.startsWith("POST ")), false);
});

test("provisionAndClaim fails closed when /v2/sync/health reports already claimed by another vault", async () => {
  let claimCalled = false;
  const fakeFetch: typeof fetch = async (input, init) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
    const method = (init?.method ?? "GET").toUpperCase();
    if (url === "/api/cf-setup/user/tokens/verify") return jsonResponse({ success: true, result: { status: "active" } });
    if (url === "/api/cf-setup/accounts") return jsonResponse({ success: true, result: [{ id: ACCT, name: "Solo" }] });
    if (url.endsWith("/workers/scripts/ward-sync") && method === "GET") return jsonResponse({ success: false }, 404);
    if (url.endsWith("/workers/subdomain")) return jsonResponse({ success: true, result: { subdomain: "solo" } });
    if (url.endsWith("/d1/database") && method === "GET") return jsonResponse({ success: true, result: [{ uuid: "db-1", name: "ward-sync-db" }] });
    if (url.endsWith("/r2/buckets") && method === "GET") return jsonResponse({ success: true, result: { buckets: [{ name: "ward-sync-blobs" }] } });
    if (url.endsWith("/workers/scripts/ward-sync") && method === "PUT") return jsonResponse({ success: true, result: {} });
    if (url.endsWith("/workers/scripts/ward-sync/subdomain") && method === "POST") return jsonResponse({ success: true, result: { enabled: true } });
    if (url.endsWith("/v2/sync/health")) return jsonResponse({ ok: true, claimed: true });
    if (url.endsWith("/v2/owner/claim")) {
      claimCalled = true;
      return jsonResponse({ outcome: "claimed" }, 201);
    }
    return jsonResponse({ success: false }, 500);
  };

  const setup = createCloudflareSetup({
    oauthClientId: "",
    redirectUri: "https://ward.orthiclabs.com/setup",
    appId: "ward",
    webOrigin: "https://ward.orthiclabs.com",
    workerName: "ward-sync",
    databaseName: "ward-sync-db",
    bucketName: "ward-sync-blobs",
    loadWorkerBundle: async () => makeBundle(),
    verifyDeviceOwnership: async () => false,
    fetchImpl: fakeFetch,
    healthPollDelayMs: 0,
  });

  await setup.connectWithToken("cf_valid_token_1234567890");
  await assert.rejects(() => setup.provisionAndClaim(OWNER_CLAIM), /already been claimed/i);
  assert.equal(claimCalled, false);
});

test("health timeout on run 1 lets a second run resume on unclaimed Worker and finish claiming", async () => {
  let workerExists = false;
  let healthReady = false;
  let claimed = false;
  let uploads = 0;

  const fakeFetch: typeof fetch = async (input, init) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
    const method = (init?.method ?? "GET").toUpperCase();
    if (url === "/api/cf-setup/user/tokens/verify") return jsonResponse({ success: true, result: { status: "active" } });
    if (url === "/api/cf-setup/accounts") return jsonResponse({ success: true, result: [{ id: ACCT, name: "Solo" }] });
    if (url.endsWith("/workers/subdomain")) return jsonResponse({ success: true, result: { subdomain: "solo" } });
    if (url.endsWith("/workers/scripts/ward-sync") && method === "GET") {
      return workerExists ? jsonResponse({ success: true, result: { id: "ward-sync" } }) : jsonResponse({ success: false }, 404);
    }
    if (url.endsWith("/d1/database") && method === "GET") return jsonResponse({ success: true, result: [{ uuid: "db-1", name: "ward-sync-db" }] });
    if (url.endsWith("/r2/buckets") && method === "GET") return jsonResponse({ success: true, result: { buckets: [{ name: "ward-sync-blobs" }] } });
    if (url.endsWith("/workers/scripts/ward-sync") && method === "PUT") {
      workerExists = true;
      uploads++;
      return jsonResponse({ success: true, result: {} });
    }
    if (url.endsWith("/workers/scripts/ward-sync/subdomain") && method === "POST") return jsonResponse({ success: true, result: { enabled: true } });
    if (url.endsWith("/v2/sync/health")) {
      return healthReady ? jsonResponse({ ok: true, claimed }) : jsonResponse({ ok: false }, 503);
    }
    if (url.endsWith("/v2/owner/claim") && method === "POST") {
      claimed = true;
      return jsonResponse({ outcome: "claimed" }, 201);
    }
    return jsonResponse({ success: false }, 500);
  };

  const setup = createCloudflareSetup({
    oauthClientId: "",
    redirectUri: "https://ward.orthiclabs.com/setup",
    appId: "ward",
    webOrigin: "https://ward.orthiclabs.com",
    workerName: "ward-sync",
    databaseName: "ward-sync-db",
    bucketName: "ward-sync-blobs",
    loadWorkerBundle: async () => makeBundle(),
    fetchImpl: fakeFetch,
    healthPollAttempts: 2,
    healthPollDelayMs: 0,
  });

  // Run 1: Worker uploads, health times out before claim.
  await setup.connectWithToken("cf_valid_token_1234567890");
  await assert.rejects(() => setup.provisionAndClaim(OWNER_CLAIM), /health check did not answer/i);
  assert.equal(workerExists, true);
  assert.equal(claimed, false);

  // Run 2: health now answers claimed: false -> resumes upload and claims cleanly.
  healthReady = true;
  await setup.connectWithToken("cf_valid_token_1234567890");
  const addr = await setup.provisionAndClaim(OWNER_CLAIM);
  assert.equal(addr, "https://ward-sync.solo.workers.dev");
  assert.equal(claimed, true);
  assert.equal(uploads, 2);
  assert.equal(setup.getState().step, "done");
});

test("onClaimed throwing on run 1 lets a second run prove ownership via device challenge without overwriting Worker", async () => {
  let workerExists = false;
  let claimed = false;
  let uploads = 0;
  let onClaimedAttempts = 0;
  let verifyCalls = 0;

  const fakeFetch: typeof fetch = async (input, init) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
    const method = (init?.method ?? "GET").toUpperCase();
    if (url === "/api/cf-setup/user/tokens/verify") return jsonResponse({ success: true, result: { status: "active" } });
    if (url === "/api/cf-setup/accounts") return jsonResponse({ success: true, result: [{ id: ACCT, name: "Solo" }] });
    if (url.endsWith("/workers/subdomain")) return jsonResponse({ success: true, result: { subdomain: "solo" } });
    if (url.endsWith("/workers/scripts/ward-sync") && method === "GET") {
      return workerExists ? jsonResponse({ success: true, result: { id: "ward-sync" } }) : jsonResponse({ success: false }, 404);
    }
    if (url.endsWith("/d1/database") && method === "GET") return jsonResponse({ success: true, result: [{ uuid: "db-1", name: "ward-sync-db" }] });
    if (url.endsWith("/r2/buckets") && method === "GET") return jsonResponse({ success: true, result: { buckets: [{ name: "ward-sync-blobs" }] } });
    if (url.endsWith("/workers/scripts/ward-sync") && method === "PUT") {
      workerExists = true;
      uploads++;
      return jsonResponse({ success: true, result: {} });
    }
    if (url.endsWith("/workers/scripts/ward-sync/subdomain") && method === "POST") return jsonResponse({ success: true, result: { enabled: true } });
    if (url.endsWith("/v2/sync/health")) return jsonResponse({ ok: true, claimed });
    if (url.endsWith("/v2/owner/claim") && method === "POST") {
      claimed = true;
      return jsonResponse({ outcome: "claimed" }, 201);
    }
    return jsonResponse({ success: false }, 500);
  };

  const setup = createCloudflareSetup({
    oauthClientId: "",
    redirectUri: "https://ward.orthiclabs.com/setup",
    appId: "ward",
    webOrigin: "https://ward.orthiclabs.com",
    workerName: "ward-sync",
    databaseName: "ward-sync-db",
    bucketName: "ward-sync-blobs",
    loadWorkerBundle: async () => makeBundle(),
    verifyDeviceOwnership: async (origin) => {
      verifyCalls++;
      return origin === "https://ward-sync.solo.workers.dev";
    },
    onClaimed: async () => {
      onClaimedAttempts++;
      if (onClaimedAttempts === 1) throw new Error("transient storage write failure");
    },
    fetchImpl: fakeFetch,
    healthPollDelayMs: 0,
  });

  // Run 1: Worker uploads and claims, then onClaimed throws.
  await setup.connectWithToken("cf_valid_token_1234567890");
  await assert.rejects(() => setup.provisionAndClaim(OWNER_CLAIM), /transient storage write failure/);
  assert.equal(claimed, true);
  assert.equal(uploads, 1);

  // Run 2: existing Worker answers claimed: true -> proves ownership via device challenge, skips upload, finishes onClaimed.
  await setup.connectWithToken("cf_valid_token_1234567890");
  const addr = await setup.provisionAndClaim(OWNER_CLAIM);
  assert.equal(addr, "https://ward-sync.solo.workers.dev");
  assert.equal(verifyCalls, 1);
  assert.equal(uploads, 1, "already-claimed Worker must never be overwritten");
  assert.equal(onClaimedAttempts, 2);
  assert.equal(setup.getState().step, "done");
});

test("upload ok then enabling workers.dev fails lets a second run resume when settings match OWNER_ROOT_SIGN_KEY and health is unclaimed", async () => {
  let workerExists = false;
  let subdomainEnabled = false;
  let enableAttempts = 0;
  let claimed = false;

  const fakeFetch: typeof fetch = async (input, init) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
    const method = (init?.method ?? "GET").toUpperCase();
    if (url === "/api/cf-setup/user/tokens/verify") return jsonResponse({ success: true, result: { status: "active" } });
    if (url === "/api/cf-setup/accounts") return jsonResponse({ success: true, result: [{ id: ACCT, name: "Solo" }] });
    if (url.endsWith("/workers/subdomain")) return jsonResponse({ success: true, result: { subdomain: "solo" } });
    if (url.endsWith("/workers/scripts/ward-sync") && method === "GET") {
      return workerExists ? jsonResponse({ success: true, result: { id: "ward-sync" } }) : jsonResponse({ success: false }, 404);
    }
    if (url.endsWith("/workers/scripts/ward-sync/subdomain") && method === "GET") {
      return jsonResponse({ success: true, result: { enabled: subdomainEnabled } });
    }
    if (url.endsWith("/workers/scripts/ward-sync/settings") && method === "GET") {
      return jsonResponse({
        success: true,
        result: { bindings: [{ type: "plain_text", name: "OWNER_ROOT_SIGN_KEY", text: OWNER_KEY }] },
      });
    }
    if (url.endsWith("/d1/database") && method === "GET") return jsonResponse({ success: true, result: [{ uuid: "db-1", name: "ward-sync-db" }] });
    if (url.endsWith("/r2/buckets") && method === "GET") return jsonResponse({ success: true, result: { buckets: [{ name: "ward-sync-blobs" }] } });
    if (url.endsWith("/workers/scripts/ward-sync") && method === "PUT") {
      workerExists = true;
      return jsonResponse({ success: true, result: {} });
    }
    if (url.endsWith("/workers/scripts/ward-sync/subdomain") && method === "POST") {
      enableAttempts++;
      if (enableAttempts === 1) return jsonResponse({ success: false, errors: [{ message: "transient 502" }] }, 502);
      subdomainEnabled = true;
      return jsonResponse({ success: true, result: { enabled: true } });
    }
    if (url.endsWith("/v2/sync/health")) {
      return subdomainEnabled ? jsonResponse({ ok: true, claimed }) : jsonResponse({ ok: false }, 404);
    }
    if (url.endsWith("/v2/owner/claim") && method === "POST") {
      claimed = true;
      return jsonResponse({ outcome: "claimed" }, 201);
    }
    return jsonResponse({ success: false }, 500);
  };

  const setup = createCloudflareSetup({
    oauthClientId: "",
    redirectUri: "https://ward.orthiclabs.com/setup",
    appId: "ward",
    webOrigin: "https://ward.orthiclabs.com",
    workerName: "ward-sync",
    databaseName: "ward-sync-db",
    bucketName: "ward-sync-blobs",
    loadWorkerBundle: async () => makeBundle(),
    fetchImpl: fakeFetch,
    healthPollDelayMs: 0,
  });

  // Run 1: upload succeeds, enabling workers.dev fails -> Worker exists with subdomain disabled.
  await setup.connectWithToken("cf_valid_token_1234567890");
  await assert.rejects(() => setup.provisionAndClaim(OWNER_CLAIM), /Could not enable the workers\.dev address/i);
  assert.equal(workerExists, true);
  assert.equal(subdomainEnabled, false);

  // Run 2: verifies matching OWNER_ROOT_SIGN_KEY in settings, enables workers.dev, sees claimed: false, and finishes claiming.
  await setup.connectWithToken("cf_valid_token_1234567890");
  const addr = await setup.provisionAndClaim(OWNER_CLAIM);
  assert.equal(addr, "https://ward-sync.solo.workers.dev");
  assert.equal(subdomainEnabled, true);
  assert.equal(claimed, true);
  assert.equal(setup.getState().step, "done");
});

test("existing Worker with workers.dev off and another OWNER_ROOT_SIGN_KEY is refused with 0 uploads", async () => {
  let uploads = 0;
  let enableCalls = 0;
  const fakeFetch: typeof fetch = async (input, init) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
    const method = (init?.method ?? "GET").toUpperCase();
    if (url === "/api/cf-setup/user/tokens/verify") return jsonResponse({ success: true, result: { status: "active" } });
    if (url === "/api/cf-setup/accounts") return jsonResponse({ success: true, result: [{ id: ACCT, name: "Solo" }] });
    if (url.endsWith("/workers/subdomain")) return jsonResponse({ success: true, result: { subdomain: "solo" } });
    if (url.endsWith("/workers/scripts/ward-sync") && method === "GET") return jsonResponse({ success: true, result: { id: "ward-sync" } });
    if (url.endsWith("/workers/scripts/ward-sync/subdomain") && method === "GET") return jsonResponse({ success: true, result: { enabled: false } });
    if (url.endsWith("/workers/scripts/ward-sync/settings") && method === "GET") {
      return jsonResponse({
        success: true,
        result: { bindings: [{ type: "plain_text", name: "OWNER_ROOT_SIGN_KEY", text: "d".repeat(64) }] },
      });
    }
    if (url.endsWith("/workers/scripts/ward-sync") && method === "PUT") { uploads++; return jsonResponse({ success: true }); }
    if (url.endsWith("/workers/scripts/ward-sync/subdomain") && method === "POST") { enableCalls++; return jsonResponse({ success: true }); }
    return jsonResponse({ success: false }, 500);
  };

  const setup = createCloudflareSetup({
    oauthClientId: "",
    redirectUri: "https://ward.orthiclabs.com/setup",
    appId: "ward",
    webOrigin: "https://ward.orthiclabs.com",
    workerName: "ward-sync",
    databaseName: "ward-sync-db",
    bucketName: "ward-sync-blobs",
    loadWorkerBundle: async () => makeBundle(),
    fetchImpl: fakeFetch,
    healthPollDelayMs: 0,
  });

  await setup.connectWithToken("cf_valid_token_1234567890");
  await assert.rejects(() => setup.provisionAndClaim(OWNER_CLAIM), /does not match this vault/i);
  assert.equal(uploads, 0);
  assert.equal(enableCalls, 0);
});

test("existing unrelated Worker with workers.dev off and no OWNER_ROOT_SIGN_KEY is refused with 0 uploads", async () => {
  let uploads = 0;
  let enableCalls = 0;
  const fakeFetch: typeof fetch = async (input, init) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
    const method = (init?.method ?? "GET").toUpperCase();
    if (url === "/api/cf-setup/user/tokens/verify") return jsonResponse({ success: true, result: { status: "active" } });
    if (url === "/api/cf-setup/accounts") return jsonResponse({ success: true, result: [{ id: ACCT, name: "Solo" }] });
    if (url.endsWith("/workers/subdomain")) return jsonResponse({ success: true, result: { subdomain: "solo" } });
    if (url.endsWith("/workers/scripts/ward-sync") && method === "GET") return jsonResponse({ success: true, result: { id: "ward-sync" } });
    if (url.endsWith("/workers/scripts/ward-sync/subdomain") && method === "GET") return jsonResponse({ success: true, result: { enabled: false } });
    if (url.endsWith("/workers/scripts/ward-sync/settings") && method === "GET") {
      return jsonResponse({ success: true, result: { bindings: [{ type: "plain_text", name: "OTHER_VAR", text: "1" }] } });
    }
    if (url.endsWith("/workers/scripts/ward-sync") && method === "PUT") { uploads++; return jsonResponse({ success: true }); }
    if (url.endsWith("/workers/scripts/ward-sync/subdomain") && method === "POST") { enableCalls++; return jsonResponse({ success: true }); }
    return jsonResponse({ success: false }, 500);
  };

  const setup = createCloudflareSetup({
    oauthClientId: "",
    redirectUri: "https://ward.orthiclabs.com/setup",
    appId: "ward",
    webOrigin: "https://ward.orthiclabs.com",
    workerName: "ward-sync",
    databaseName: "ward-sync-db",
    bucketName: "ward-sync-blobs",
    loadWorkerBundle: async () => makeBundle(),
    fetchImpl: fakeFetch,
    healthPollDelayMs: 0,
  });

  await setup.connectWithToken("cf_valid_token_1234567890");
  await assert.rejects(() => setup.provisionAndClaim(OWNER_CLAIM), /does not match this vault/i);
  assert.equal(uploads, 0);
  assert.equal(enableCalls, 0);
});

test("existing Worker with workers.dev off, matching OWNER_ROOT_SIGN_KEY, and claimed: true finishes via ownership proof with 0 uploads", async () => {
  let uploads = 0;
  let subdomainEnabled = false;
  let verifyCalls = 0;
  let claimedAddr = "";

  const fakeFetch: typeof fetch = async (input, init) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
    const method = (init?.method ?? "GET").toUpperCase();
    if (url === "/api/cf-setup/user/tokens/verify") return jsonResponse({ success: true, result: { status: "active" } });
    if (url === "/api/cf-setup/accounts") return jsonResponse({ success: true, result: [{ id: ACCT, name: "Solo" }] });
    if (url.endsWith("/workers/subdomain")) return jsonResponse({ success: true, result: { subdomain: "solo" } });
    if (url.endsWith("/workers/scripts/ward-sync") && method === "GET") return jsonResponse({ success: true, result: { id: "ward-sync" } });
    if (url.endsWith("/workers/scripts/ward-sync/subdomain") && method === "GET") return jsonResponse({ success: true, result: { enabled: subdomainEnabled } });
    if (url.endsWith("/workers/scripts/ward-sync/settings") && method === "GET") {
      return jsonResponse({
        success: true,
        result: { bindings: [{ type: "plain_text", name: "OWNER_ROOT_SIGN_KEY", text: OWNER_KEY }] },
      });
    }
    if (url.endsWith("/workers/scripts/ward-sync/subdomain") && method === "POST") {
      subdomainEnabled = true;
      return jsonResponse({ success: true, result: { enabled: true } });
    }
    if (url.endsWith("/v2/sync/health")) {
      assert.equal(subdomainEnabled, true);
      return jsonResponse({ ok: true, claimed: true });
    }
    if (url.endsWith("/workers/scripts/ward-sync") && method === "PUT") { uploads++; return jsonResponse({ success: true }); }
    return jsonResponse({ success: false }, 500);
  };

  const setup = createCloudflareSetup({
    oauthClientId: "",
    redirectUri: "https://ward.orthiclabs.com/setup",
    appId: "ward",
    webOrigin: "https://ward.orthiclabs.com",
    workerName: "ward-sync",
    databaseName: "ward-sync-db",
    bucketName: "ward-sync-blobs",
    loadWorkerBundle: async () => makeBundle(),
    verifyDeviceOwnership: async (origin) => {
      verifyCalls++;
      return origin === "https://ward-sync.solo.workers.dev";
    },
    onClaimed: async (addr) => {
      claimedAddr = addr;
    },
    fetchImpl: fakeFetch,
    healthPollDelayMs: 0,
  });

  await setup.connectWithToken("cf_valid_token_1234567890");
  const addr = await setup.provisionAndClaim(OWNER_CLAIM);
  assert.equal(addr, "https://ward-sync.solo.workers.dev");
  assert.equal(claimedAddr, "https://ward-sync.solo.workers.dev");
  assert.equal(uploads, 0);
  assert.equal(verifyCalls, 1);
  assert.equal(setup.getState().step, "done");
  assert.equal(setup.getState().authMethod, "token");
});

test("OAuth scopes omit offline_access and OAuth token is revoked on completion, failure, and reset (never for API tokens)", async () => {
  assert.ok(!CLOUDFLARE_SETUP_SCOPES.includes("offline_access"));

  const storageMap = new Map<string, string>();
  const storage = {
    getItem: (k: string) => storageMap.get(k) ?? null,
    setItem: (k: string, v: string) => { storageMap.set(k, v); },
    removeItem: (k: string) => { storageMap.delete(k); },
  };
  const revoked: Array<{ token: string; clientId: string }> = [];
  const signals: Array<AbortSignal | null | undefined> = [];
  let failSubdomain = false;
  let navigatedUrl = "";

  const fakeFetch: typeof fetch = async (input, init) => {
    const url = typeof input === "string" ? input : input.toString();
    const method = (init?.method ?? "GET").toUpperCase();
    if (url === "https://dash.cloudflare.com/oauth2/token") {
      return new Response(JSON.stringify({ access_token: "cf_oauth_tok_1234567890" }), { status: 200 });
    }
    if (url === "https://dash.cloudflare.com/oauth2/revoke") {
      const params = new URLSearchParams(String(init?.body ?? ""));
      signals.push(init?.signal);
      revoked.push({ token: params.get("token") ?? "", clientId: params.get("client_id") ?? "" });
      return new Response("", { status: 200 });
    }
    if (url.endsWith("/accounts") && method === "GET") {
      return new Response(JSON.stringify({ success: true, result: [{ id: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", name: "Solo" }] }), { status: 200 });
    }
    if (url.endsWith("/workers/subdomain") && method === "GET") {
      if (failSubdomain) return new Response(JSON.stringify({ success: false, errors: [{ message: "no subdomain" }] }), { status: 404 });
      return new Response(JSON.stringify({ success: true, result: { subdomain: "solo" } }), { status: 200 });
    }
    if (url.endsWith("/workers/scripts/ward-sync") && method === "GET") return new Response("{}", { status: 404 });
    if (url.endsWith("/workers/scripts/ward-sync/settings")) return new Response("{}", { status: 404 });
    if (url.endsWith("/d1/database") && method === "GET") return new Response(JSON.stringify({ success: true, result: [] }), { status: 200 });
    if (url.endsWith("/d1/database") && method === "POST") return new Response(JSON.stringify({ success: true, result: { uuid: "11111111-1111-1111-1111-111111111111" } }), { status: 200 });
    if (url.endsWith("/r2/buckets") && method === "GET") return new Response(JSON.stringify({ success: true, result: { buckets: [] } }), { status: 200 });
    if (url.endsWith("/r2/buckets") && method === "POST") return new Response(JSON.stringify({ success: true, result: {} }), { status: 200 });
    if (url.endsWith("/workers/scripts/ward-sync") && method === "PUT") return new Response(JSON.stringify({ success: true, result: {} }), { status: 200 });
    if (url.endsWith("/workers/scripts/ward-sync/subdomain") && method === "POST") return new Response(JSON.stringify({ success: true, result: { enabled: true } }), { status: 200 });
    if (url === "https://ward-sync.solo.workers.dev/v2/sync/health") {
      return new Response(JSON.stringify({ ok: true, claimed: false }), { status: 200 });
    }
    if (url === "https://ward-sync.solo.workers.dev/v2/owner/claim") {
      return new Response(JSON.stringify({ outcome: "claimed" }), { status: 201 });
    }
    if (url.endsWith("/user/tokens/verify")) {
      return new Response(JSON.stringify({ success: true, result: { status: "active" } }), { status: 200 });
    }
    throw new Error(`unexpected fetch ${method} ${url}`);
  };

  const makeSetup = (prepareOwnerClaim?: () => Promise<typeof OWNER_CLAIM>) => createCloudflareSetup({
    ...(prepareOwnerClaim ? { prepareOwnerClaim } : {}),
    oauthClientId: "test-oauth-client",
    redirectUri: "https://example.test/setup",
    appId: "app",
    webOrigin: "https://example.test",
    workerName: "ward-sync",
    databaseName: "ward-sync-db",
    bucketName: "ward-sync-blobs",
    loadWorkerBundle: async () => makeBundle(),
    fetchImpl: fakeFetch,
    navigate: (u) => { navigatedUrl = u; },
    storage,
    healthPollDelayMs: 0,
  });

  // 1. OAuth success revokes token after provisionAndClaim.
  const s1 = makeSetup();
  await s1.connect();
  const state1 = new URL(navigatedUrl).searchParams.get("state")!;
  await s1.finishCallback(`https://example.test/setup?code=code1&state=${state1}`);
  assert.equal(s1.getState().step, "connected");
  assert.equal(s1.getState().authMethod, "oauth");
  await s1.provisionAndClaim(OWNER_CLAIM);
  assert.deepEqual(revoked, [{ token: "cf_oauth_tok_1234567890", clientId: "test-oauth-client" }]);

  // 2. OAuth failure in provisionAndClaim revokes token.
  revoked.length = 0;
  failSubdomain = true;
  const s2 = makeSetup();
  await s2.connect();
  const state2 = new URL(navigatedUrl).searchParams.get("state")!;
  await s2.finishCallback(`https://example.test/setup?code=code2&state=${state2}`);
  await assert.rejects(() => s2.provisionAndClaim(OWNER_CLAIM));
  assert.deepEqual(revoked, [{ token: "cf_oauth_tok_1234567890", clientId: "test-oauth-client" }]);

  // 3. OAuth reset() while connected revokes token.
  revoked.length = 0;
  failSubdomain = false;
  const s3 = makeSetup();
  await s3.connect();
  const state3 = new URL(navigatedUrl).searchParams.get("state")!;
  await s3.finishCallback(`https://example.test/setup?code=code3&state=${state3}`);
  s3.reset();
  await new Promise((r) => setTimeout(r, 10));
  assert.deepEqual(revoked, [{ token: "cf_oauth_tok_1234567890", clientId: "test-oauth-client" }]);

  // 4. Token path NEVER calls /oauth2/revoke.
  revoked.length = 0;
  const s4 = makeSetup();
  await s4.connectWithToken("cf_api_token_1234567890");
  assert.equal(s4.getState().authMethod, "token");
  await s4.provisionAndClaim(OWNER_CLAIM);
  assert.equal(revoked.length, 0);

  // 5. With prepareOwnerClaim, a failure on either side of the hand-over revokes the token once.
  for (const prepare of [async () => OWNER_CLAIM, async () => { throw new Error("no owner key"); }]) {
    revoked.length = 0;
    failSubdomain = true;
    const s5 = makeSetup(prepare);
    await s5.connect();
    const state5 = new URL(navigatedUrl).searchParams.get("state")!;
    await s5.finishCallback(`https://example.test/setup?code=code5&state=${state5}`);
    assert.equal(s5.getState().step, "failed");
    assert.equal(revoked.length, 1);
  }

  // A revocation that Cloudflare never answers must not hold up setup, so each one can time out.
  assert.ok(signals.length > 0 && signals.every((signal) => signal instanceof AbortSignal));
});
