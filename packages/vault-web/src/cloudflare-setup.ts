// Browser-side Cloudflare single-owner sync setup client (`CloudflareSetup`).
//
// Supports two paths into the user's own Cloudflare account:
// 1. OAuth Authorization Code + PKCE (S256, token_endpoint_auth_method: "none") against `dash.cloudflare.com`.
// 2. Pasted API token created from Cloudflare's pre-filled permission template URL (verified before use and dropped).
//
// All `api.cloudflare.com` calls travel through the same-origin setup relay (`/api/cf-setup/*`) using the user's own
// bearer token because `api.cloudflare.com` rejects direct browser CORS preflight. The token and the one-time
// `ENROLMENT_CLAIM_SECRET` are never persisted in localStorage, IndexedDB, state, or URLs, and are discarded once setup
// finishes or fails.

import { createStore, type Observable } from "./observable.js";

const CF_AUTHORIZE_URL = "https://dash.cloudflare.com/oauth2/auth";
const CF_TOKEN_URL = "https://dash.cloudflare.com/oauth2/token";
const CF_TOKEN_TEMPLATE_BASE = "https://dash.cloudflare.com/profile/api-tokens";
const PKCE_STORAGE_KEY = "rk.cf_setup.pkce.v1";

/** Minimal dot-delimited OAuth scopes accepted by Cloudflare's OAuth scope registry for single-owner sync setup. */
export const CLOUDFLARE_SETUP_SCOPES: readonly string[] = Object.freeze([
  "account-settings.read",
  "memberships.read",
  "workers-scripts.write",
  "d1.write",
  "workers-r2.write",
]);

export type CloudflareSetupStep = "idle" | "authorizing" | "choosing_account" | "creating" | "done" | "failed";

export interface CloudflareAccountChoice {
  readonly id: string;
  readonly name: string;
}

export interface CloudflareSetupState {
  readonly step: CloudflareSetupStep;
  readonly busy: boolean;
  readonly error: string;
  readonly signInAddress: string;
  /** Populated only when `step === "choosing_account"` because the user has multiple Cloudflare accounts. */
  readonly accounts: readonly CloudflareAccountChoice[];
}

export interface CloudflareD1Migration {
  /** Stable migration identifier (for example `"0001_init.sql"`), recorded in `_rk_setup_migrations`. */
  readonly id: string;
  /** SQL text applied once to the D1 database. */
  readonly sql: string;
}

export interface CloudflareWorkerModulePart {
  /** Module filename in the Worker bundle (for example `"index.js"`, `"index_bg.js"`, `"index_bg.wasm"`). */
  readonly name: string;
  /** Content type (`"application/javascript+module"` or `"application/wasm"`). */
  readonly contentType: string;
  /** Raw bytes of the module part. */
  readonly content: Uint8Array;
}

export interface CloudflareWorkerBundle {
  readonly mainModule: string;
  readonly compatibilityDate: string;
  readonly parts: readonly CloudflareWorkerModulePart[];
  /** Optional ordered D1 migrations shipped alongside the Worker bundle. */
  readonly migrations?: readonly CloudflareD1Migration[];
}

export interface CloudflareClaimContext {
  readonly signInAddress: string;
  /** One-time claim secret stored as `ENROLMENT_CLAIM_SECRET` on the new Worker; passed once and never persisted. */
  readonly claimSecret: string;
}

export interface CloudflareSetupOptions {
  /** Same-origin relay base path (default `"/api/cf-setup"`). */
  readonly relayBasePath?: string;
  /** Cloudflare OAuth client ID (for PKCE sign-in). Leave empty to disable OAuth until a client is configured. */
  readonly oauthClientId: string;
  /** Registered OAuth redirect URI on this web app's origin (for example `https://vault.example.com/`). */
  readonly redirectUri: string;
  /** Exact dot-delimited scopes (defaults to `CLOUDFLARE_SETUP_SCOPES`). */
  readonly scopes?: readonly string[];
  /** App identifier passed in `ALLOWED_APPS` and `RECOVERY_APP` Worker vars. */
  readonly appId: string;
  /** Bare HTTPS origin of this web app, passed in `WEB_ORIGINS` so the sync Worker allows it. */
  readonly webOrigin: string;
  /** Resource names created inside the user's Cloudflare account. */
  readonly workerName: string;
  readonly databaseName: string;
  readonly bucketName: string;
  /** Ordered D1 SQL migrations applied idempotently (optional if supplied by `loadWorkerBundle().migrations`). */
  readonly migrations?: readonly CloudflareD1Migration[];
  /** Lazy loader returning the compiled Rust sync Worker bundle parts (main JS + WASM). */
  readonly loadWorkerBundle: () => Promise<CloudflareWorkerBundle>;
  /**
   * Called once right after the new sync Worker passes its health check, receiving the one-time `claimSecret`
   * so the caller can complete `POST /v2/owner/claim` immediately. Never persisted in state or storage.
   */
  readonly onClaimReady: (context: CloudflareClaimContext) => Promise<void>;
  /** Label shown in Cloudflare's pre-filled API token template. */
  readonly tokenTemplateName?: string;
  /** Optional overrides for testing. */
  readonly fetchImpl?: typeof fetch;
  readonly navigate?: (url: string) => void;
  readonly storage?: Pick<Storage, "getItem" | "setItem" | "removeItem">;
  readonly healthPollAttempts?: number;
  readonly healthPollDelayMs?: number;
}

export interface CloudflareSetup extends Observable<CloudflareSetupState> {
  connect(): Promise<void>;
  connectWithToken(token: string): Promise<void>;
  /** Continues provisioning after `step === "choosing_account"` with the account ID the user chose. */
  selectAccount(accountId: string): Promise<void>;
  /** Completes an OAuth redirect callback if `url` carries `?code=...&state=...`. Returns `true` if handled. */
  finishCallback(url: string): Promise<boolean>;
  readonly tokenTemplateUrl: string;
}

function base64Url(bytes: Uint8Array): string {
  let binary = "";
  for (let i = 0; i < bytes.length; i++) binary += String.fromCharCode(bytes[i]!);
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

function randomBytes(length: number): Uint8Array {
  const out = new Uint8Array(length);
  crypto.getRandomValues(out);
  return out;
}

function randomHex(byteCount: number): string {
  const bytes = randomBytes(byteCount);
  let out = "";
  for (let i = 0; i < bytes.length; i++) out += bytes[i]!.toString(16).padStart(2, "0");
  return out;
}

/** Generates an RFC 7636 PKCE verifier, S256 challenge, and CSRF state token. */
export async function generatePkcePair(): Promise<{ verifier: string; challenge: string; state: string }> {
  const verifier = base64Url(randomBytes(32));
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier)));
  const challenge = base64Url(digest);
  const state = base64Url(randomBytes(24));
  return { verifier, challenge, state };
}

/** Builds Cloudflare's dashboard API token template URL with the minimum setup permissions pre-selected. */
export function buildCloudflareTokenTemplateUrl(name = "Sync Vault Setup"): string {
  const keys = [
    { key: "account_settings", type: "read" },
    { key: "workers_scripts", type: "edit" },
    { key: "d1", type: "edit" },
    { key: "workers_r2", type: "edit" },
  ];
  return `${CF_TOKEN_TEMPLATE_BASE}?permissionGroupKeys=${encodeURIComponent(JSON.stringify(keys))}&name=${encodeURIComponent(name)}`;
}

interface CfEnvelope<T> {
  readonly success?: boolean;
  readonly result?: T;
  readonly errors?: ReadonlyArray<{ readonly code?: number; readonly message?: string }>;
}

interface D1QueryResultRow {
  readonly results?: ReadonlyArray<Record<string, unknown>>;
}

function cfErrorMessage(status: number, body: CfEnvelope<unknown> | null, fallback: string): string {
  const first = body?.errors?.[0];
  if (first?.message) return `${fallback}: ${first.message} (HTTP ${status})`;
  return `${fallback} (HTTP ${status})`;
}

async function parseJsonSafe<T>(res: Response): Promise<T | null> {
  try {
    return (await res.json()) as T;
  } catch {
    return null;
  }
}

function defaultStorage(): Pick<Storage, "getItem" | "setItem" | "removeItem"> | null {
  try {
    return typeof sessionStorage !== "undefined" ? sessionStorage : null;
  } catch {
    return null;
  }
}

/**
 * Creates a `CloudflareSetup` controller implementing OAuth PKCE sign-in, token fallback, account selection when
 * multiple accounts exist, idempotent D1 migrations, existing-Worker protection, Worker/R2/secrets provisioning,
 * health verification, and one-time claim secret handoff via `onClaimReady`.
 */
export function createCloudflareSetup(options: CloudflareSetupOptions): CloudflareSetup {
  const relayBase = (options.relayBasePath ?? "/api/cf-setup").replace(/\/+$/, "");
  const scopes = options.scopes ?? CLOUDFLARE_SETUP_SCOPES;
  const fetchImpl = options.fetchImpl ?? fetch;
  const navigate = options.navigate ?? ((url: string) => {
    if (typeof window !== "undefined") window.location.assign(url);
  });
  const storage = options.storage ?? defaultStorage();
  const healthAttempts = Math.max(1, options.healthPollAttempts ?? 12);
  const healthDelayMs = Math.max(0, options.healthPollDelayMs ?? 1500);
  const tokenTemplateUrl = buildCloudflareTokenTemplateUrl(options.tokenTemplateName);

  const state = createStore<CloudflareSetupState>({
    step: "idle",
    busy: false,
    error: "",
    signInAddress: "",
    accounts: [],
  });

  // Held in closure memory ONLY while waiting for the user to pick one of multiple Cloudflare accounts.
  let pendingToken: string | null = null;

  async function relayJson<T>(
    token: string,
    method: string,
    subpath: string,
    body?: unknown,
  ): Promise<{ status: number; ok: boolean; data: CfEnvelope<T> | null }> {
    const headers: Record<string, string> = {
      Authorization: `Bearer ${token}`,
      Accept: "application/json",
    };
    let encoded: BodyInit | undefined;
    if (body !== undefined) {
      headers["Content-Type"] = "application/json";
      encoded = JSON.stringify(body);
    }
    const res = await fetchImpl(`${relayBase}${subpath}`, {
      method,
      headers,
      body: encoded,
    });
    const data = await parseJsonSafe<CfEnvelope<T>>(res);
    return { status: res.status, ok: res.ok && data?.success !== false, data };
  }

  async function ensureD1Database(token: string, accountId: string): Promise<string> {
    const listed = await relayJson<ReadonlyArray<{ uuid: string; name: string }>>(
      token,
      "GET",
      `/accounts/${accountId}/d1/database`,
    );
    if (listed.ok && Array.isArray(listed.data?.result)) {
      const existing = listed.data.result.find((db) => db.name === options.databaseName);
      if (existing?.uuid) return existing.uuid;
    }
    const created = await relayJson<{ uuid: string }>(token, "POST", `/accounts/${accountId}/d1/database`, {
      name: options.databaseName,
    });
    if (!created.ok || !created.data?.result?.uuid) {
      throw new Error(cfErrorMessage(created.status, created.data, "Could not create the D1 database"));
    }
    return created.data.result.uuid;
  }

  async function applyMigrationsIdempotently(
    token: string,
    accountId: string,
    dbUuid: string,
    migrations: readonly CloudflareD1Migration[],
  ): Promise<void> {
    if (migrations.length === 0) {
      throw new Error("No database migrations were supplied for sync setup.");
    }
    const queryPath = `/accounts/${accountId}/d1/database/${dbUuid}/query`;
    const initTable = await relayJson<unknown>(token, "POST", queryPath, {
      sql: "CREATE TABLE IF NOT EXISTS _rk_setup_migrations (id TEXT PRIMARY KEY, applied_at INTEGER NOT NULL);",
    });
    if (!initTable.ok) {
      throw new Error(cfErrorMessage(initTable.status, initTable.data, "Could not prepare migration tracking table"));
    }

    const existing = await relayJson<ReadonlyArray<D1QueryResultRow>>(token, "POST", queryPath, {
      sql: "SELECT id FROM _rk_setup_migrations;",
    });
    if (!existing.ok) {
      throw new Error(cfErrorMessage(existing.status, existing.data, "Could not inspect applied database migrations"));
    }
    const applied = new Set<string>();
    const rows = existing.data?.result?.[0]?.results ?? [];
    for (const row of rows) {
      if (typeof row["id"] === "string") applied.add(row["id"]);
    }

    for (const migration of migrations) {
      if (applied.has(migration.id)) continue;
      const run = await relayJson<unknown>(token, "POST", queryPath, { sql: migration.sql });
      if (!run.ok) {
        throw new Error(cfErrorMessage(run.status, run.data, `Could not apply database migration ${migration.id}`));
      }
      const mark = await relayJson<unknown>(token, "POST", queryPath, {
        sql: "INSERT OR IGNORE INTO _rk_setup_migrations (id, applied_at) VALUES (?, ?);",
        params: [migration.id, Date.now()],
      });
      if (!mark.ok) {
        throw new Error(cfErrorMessage(mark.status, mark.data, `Could not record database migration ${migration.id}`));
      }
      applied.add(migration.id);
    }
  }

  async function ensureR2Bucket(token: string, accountId: string): Promise<void> {
    const listed = await relayJson<{ buckets?: ReadonlyArray<{ name: string }> } | ReadonlyArray<{ name: string }>>(
      token,
      "GET",
      `/accounts/${accountId}/r2/buckets`,
    );
    if (listed.ok) {
      const result = listed.data?.result;
      const buckets: ReadonlyArray<{ name: string }> = Array.isArray(result)
        ? result
        : ((result && "buckets" in result ? result.buckets : undefined) ?? []);
      if (buckets.some((b) => b.name === options.bucketName)) return;
    }
    const created = await relayJson<unknown>(token, "POST", `/accounts/${accountId}/r2/buckets`, {
      name: options.bucketName,
    });
    if (created.ok || created.status === 409) return;
    throw new Error(
      cfErrorMessage(
        created.status,
        created.data,
        "Could not create the R2 bucket (check that R2 is enabled on this Cloudflare account)",
      ),
    );
  }

  async function assertWorkerDoesNotExist(token: string, accountId: string): Promise<void> {
    const res = await fetchImpl(`${relayBase}/accounts/${accountId}/workers/scripts/${options.workerName}`, {
      method: "GET",
      headers: {
        Authorization: `Bearer ${token}`,
        Accept: "application/json",
      },
    });
    if (res.status === 404) return;
    if (res.ok) {
      throw new Error(
        `A sync service named "${options.workerName}" already exists in this Cloudflare account. Existing secrets and Worker code were not modified.`,
      );
    }
    const data = await parseJsonSafe<CfEnvelope<unknown>>(res);
    throw new Error(cfErrorMessage(res.status, data, "Could not check whether the sync Worker already exists"));
  }

  async function uploadWorker(token: string, accountId: string, dbUuid: string, bundle: CloudflareWorkerBundle): Promise<void> {
    const metadata = {
      main_module: bundle.mainModule,
      compatibility_date: bundle.compatibilityDate,
      bindings: [
        { type: "d1", name: "DB_0", id: dbUuid },
        { type: "r2_bucket", name: "BLOBS", bucket_name: options.bucketName },
        { type: "plain_text", name: "DEPLOYMENT_MODE", text: "single-owner" },
        { type: "plain_text", name: "CF_PLAN", text: "free" },
        { type: "plain_text", name: "MAX_SAVE_RECORDS", text: "35" },
        { type: "plain_text", name: "ALLOWED_APPS", text: options.appId },
        { type: "plain_text", name: "RECOVERY_APP", text: options.appId },
        { type: "plain_text", name: "WEB_ORIGINS", text: options.webOrigin },
        { type: "plain_text", name: "RATE_LIMIT_PER_MINUTE", text: "1200" },
        { type: "plain_text", name: "ACCOUNT_STORAGE_CAP_BYTES", text: "262144000" },
        { type: "plain_text", name: "FILE_STORAGE_CAP_BYTES", text: "1073741824" },
        { type: "plain_text", name: "BLOB_SPILL_BYTES", text: "65536" },
      ],
    };

    const form = new FormData();
    form.append("metadata", new Blob([JSON.stringify(metadata)], { type: "application/json" }));
    for (const part of bundle.parts) {
      const copy = new Uint8Array(part.content.byteLength);
      copy.set(part.content);
      form.append(part.name, new Blob([copy], { type: part.contentType }), part.name);
    }

    const res = await fetchImpl(`${relayBase}/accounts/${accountId}/workers/scripts/${options.workerName}`, {
      method: "PUT",
      headers: {
        Authorization: `Bearer ${token}`,
        Accept: "application/json",
      },
      body: form,
    });
    const data = await parseJsonSafe<CfEnvelope<unknown>>(res);
    if (!res.ok || data?.success === false) {
      throw new Error(cfErrorMessage(res.status, data, "Could not upload the sync Worker"));
    }
  }

  async function waitForHealth(workerOrigin: string): Promise<void> {
    for (let attempt = 0; attempt < healthAttempts; attempt++) {
      try {
        const res = await fetchImpl(`${workerOrigin}/v2/sync/health`, { method: "GET" });
        if (res.ok) {
          const json = await parseJsonSafe<{ ok?: boolean }>(res);
          if (json?.ok === true) return;
        }
      } catch {
        // Worker edge route may still be propagating.
      }
      if (attempt + 1 < healthAttempts && healthDelayMs > 0) {
        await new Promise((r) => setTimeout(r, healthDelayMs));
      }
    }
    throw new Error("The sync service was created, but its health check did not answer yet. Try again in a moment.");
  }

  async function provisionAccount(token: string, accountId: string): Promise<void> {
    state.set({ step: "creating", busy: true, error: "", signInAddress: "", accounts: [] });
    try {
      // 1. Refuse to overwrite an existing Worker or rotate its live secrets.
      await assertWorkerDoesNotExist(token, accountId);

      // 2. Check workers.dev subdomain.
      const subRes = await relayJson<{ subdomain?: string }>(
        token,
        "GET",
        `/accounts/${accountId}/workers/subdomain`,
      );
      const subdomain = subRes.data?.result?.subdomain;
      if (!subRes.ok || !subdomain) {
        throw new Error(
          "Your Cloudflare account does not have a workers.dev subdomain yet. Claim one once in the Cloudflare dashboard under Workers & Pages, then retry.",
        );
      }

      // 3. Load Worker bundle (which may carry the canonical migrations) and create/migrate D1.
      const bundle = await options.loadWorkerBundle();
      const migrations = (bundle.migrations && bundle.migrations.length > 0 ? bundle.migrations : options.migrations) ?? [];
      const dbUuid = await ensureD1Database(token, accountId);
      await applyMigrationsIdempotently(token, accountId, dbUuid, migrations);

      // 4. Create (or reuse) R2 bucket.
      await ensureR2Bucket(token, accountId);

      // 5. Upload Worker module + bindings + vars.
      await uploadWorker(token, accountId, dbUuid, bundle);

      // 6. Set fresh per-deployment secrets.
      const jwtSecret = randomHex(32);
      const claimSecret = randomHex(32);
      for (const [name, text] of [
        ["SYNC_JWT_SECRET", jwtSecret],
        ["ENROLMENT_CLAIM_SECRET", claimSecret],
      ] as const) {
        const sec = await relayJson<unknown>(
          token,
          "PUT",
          `/accounts/${accountId}/workers/scripts/${options.workerName}/secrets`,
          { name, text, type: "secret_text" },
        );
        if (!sec.ok) {
          throw new Error(cfErrorMessage(sec.status, sec.data, `Could not set Worker secret ${name}`));
        }
      }

      // 7. Enable workers.dev subdomain on the script.
      const en = await relayJson<unknown>(
        token,
        "POST",
        `/accounts/${accountId}/workers/scripts/${options.workerName}/subdomain`,
        { enabled: true },
      );
      if (!en.ok) {
        throw new Error(cfErrorMessage(en.status, en.data, "Could not enable the workers.dev address"));
      }

      // 8. Verify health route, then hand the one-time claim secret to the caller once to claim ownership.
      const signInAddress = `https://${options.workerName}.${subdomain}.workers.dev`;
      await waitForHealth(signInAddress);
      await options.onClaimReady({ signInAddress, claimSecret });

      state.set({ step: "done", busy: false, error: "", signInAddress, accounts: [] });
    } catch (err) {
      state.set({
        step: "failed",
        busy: false,
        error: err instanceof Error ? err.message : "Cloudflare setup failed.",
        signInAddress: "",
        accounts: [],
      });
    }
  }

  async function startWithToken(token: string, verifyUserToken: boolean): Promise<void> {
    pendingToken = null;
    state.set({ step: "creating", busy: true, error: "", signInAddress: "", accounts: [] });
    try {
      if (verifyUserToken) {
        const verified = await relayJson<{ status?: string }>(token, "GET", "/user/tokens/verify");
        if (!verified.ok || verified.data?.result?.status !== "active") {
          throw new Error(cfErrorMessage(verified.status, verified.data, "Cloudflare did not accept that token"));
        }
      }

      const accountsRes = await relayJson<ReadonlyArray<{ id: string; name?: string }>>(token, "GET", "/accounts");
      if (!accountsRes.ok) {
        throw new Error(cfErrorMessage(accountsRes.status, accountsRes.data, "Could not read your Cloudflare accounts"));
      }
      const choices: CloudflareAccountChoice[] = (accountsRes.data?.result ?? [])
        .filter((a) => typeof a.id === "string" && a.id.length > 0)
        .map((a) => ({ id: a.id, name: a.name || a.id }));

      if (choices.length === 0) {
        throw new Error(
          "No Cloudflare account was returned. Check that Public OAuth App access is enabled for your account.",
        );
      }

      if (choices.length > 1) {
        pendingToken = token;
        state.set({ step: "choosing_account", busy: false, error: "", signInAddress: "", accounts: choices });
        return;
      }

      await provisionAccount(token, choices[0]!.id);
    } catch (err) {
      pendingToken = null;
      state.set({
        step: "failed",
        busy: false,
        error: err instanceof Error ? err.message : "Cloudflare setup failed.",
        signInAddress: "",
        accounts: [],
      });
    }
  }

  return {
    subscribe: state.subscribe,
    getState: state.getState,
    tokenTemplateUrl,

    async connect(): Promise<void> {
      pendingToken = null;
      if (!options.oauthClientId.trim()) {
        state.set({
          step: "failed",
          busy: false,
          error: "Cloudflare sign-in is not configured in this build. Use a Cloudflare API token instead.",
          signInAddress: "",
          accounts: [],
        });
        return;
      }
      state.set({ step: "authorizing", busy: true, error: "", signInAddress: "", accounts: [] });
      try {
        const { verifier, challenge, state: csrf } = await generatePkcePair();
        storage?.setItem(PKCE_STORAGE_KEY, JSON.stringify({ verifier, state: csrf }));

        const authUrl = new URL(CF_AUTHORIZE_URL);
        authUrl.searchParams.set("response_type", "code");
        authUrl.searchParams.set("client_id", options.oauthClientId);
        authUrl.searchParams.set("redirect_uri", options.redirectUri);
        authUrl.searchParams.set("scope", scopes.join(" "));
        authUrl.searchParams.set("code_challenge", challenge);
        authUrl.searchParams.set("code_challenge_method", "S256");
        authUrl.searchParams.set("state", csrf);
        navigate(authUrl.toString());
      } catch (err) {
        state.set({
          step: "failed",
          busy: false,
          error: err instanceof Error ? err.message : "Could not start Cloudflare sign-in.",
          signInAddress: "",
          accounts: [],
        });
      }
    },

    async selectAccount(accountId: string): Promise<void> {
      const token = pendingToken;
      const current = state.getState();
      if (!token || current.step !== "choosing_account") {
        state.set({ step: "failed", busy: false, error: "Sign-in session expired. Start again.", signInAddress: "", accounts: [] });
        return;
      }
      if (!current.accounts.some((a) => a.id === accountId)) {
        state.set({ step: "failed", busy: false, error: "Unknown Cloudflare account selected.", signInAddress: "", accounts: [] });
        pendingToken = null;
        return;
      }
      pendingToken = null;
      await provisionAccount(token, accountId);
    },

    async finishCallback(callbackUrl: string): Promise<boolean> {
      const parsed = new URL(callbackUrl);
      const errParam = parsed.searchParams.get("error");
      const code = parsed.searchParams.get("code");
      const returnedState = parsed.searchParams.get("state");
      if (!errParam && !code) return false;

      const rawSaved = storage?.getItem(PKCE_STORAGE_KEY) ?? null;
      storage?.removeItem(PKCE_STORAGE_KEY);

      if (errParam) {
        const desc = parsed.searchParams.get("error_description") || errParam;
        state.set({ step: "failed", busy: false, error: `Cloudflare sign-in was cancelled: ${desc}`, signInAddress: "", accounts: [] });
        return true;
      }

      if (!rawSaved) {
        state.set({ step: "failed", busy: false, error: "Sign-in session expired. Start again.", signInAddress: "", accounts: [] });
        return true;
      }

      let saved: { verifier?: string; state?: string };
      try {
        saved = JSON.parse(rawSaved) as { verifier?: string; state?: string };
      } catch {
        state.set({ step: "failed", busy: false, error: "Sign-in session was unreadable. Start again.", signInAddress: "", accounts: [] });
        return true;
      }

      if (!saved.verifier || !saved.state || saved.state !== returnedState) {
        state.set({ step: "failed", busy: false, error: "Cloudflare sign-in state did not match. Start again.", signInAddress: "", accounts: [] });
        return true;
      }

      state.set({ step: "authorizing", busy: true, error: "", signInAddress: "", accounts: [] });
      let accessToken: string;
      try {
        const tokRes = await fetchImpl(CF_TOKEN_URL, {
          method: "POST",
          headers: { "Content-Type": "application/x-www-form-urlencoded" },
          body: new URLSearchParams({
            grant_type: "authorization_code",
            client_id: options.oauthClientId,
            code: code!,
            redirect_uri: options.redirectUri,
            code_verifier: saved.verifier,
          }).toString(),
        });
        const tokJson = await parseJsonSafe<{ access_token?: string; error_description?: string; error?: string }>(tokRes);
        if (!tokRes.ok || !tokJson?.access_token) {
          const reason = tokJson?.error_description || tokJson?.error || `HTTP ${tokRes.status}`;
          state.set({ step: "failed", busy: false, error: `Cloudflare token exchange failed: ${reason}`, signInAddress: "", accounts: [] });
          return true;
        }
        accessToken = tokJson.access_token;
      } catch (err) {
        state.set({
          step: "failed",
          busy: false,
          error: `Cloudflare token exchange failed: ${err instanceof Error ? err.message : "network error"}`,
          signInAddress: "",
          accounts: [],
        });
        return true;
      }

      await startWithToken(accessToken, false);
      return true;
    },

    async connectWithToken(rawToken: string): Promise<void> {
      const token = rawToken.trim();
      if (token.length < 10) {
        state.set({ step: "failed", busy: false, error: "Paste a valid Cloudflare API token.", signInAddress: "", accounts: [] });
        return;
      }
      await startWithToken(token, true);
    },
  };
}
