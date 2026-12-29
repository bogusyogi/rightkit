// Browser-side Cloudflare single-owner sync setup client (`CloudflareSetup`).
//
// Supports two paths into the user's own Cloudflare account:
// 1. OAuth Authorization Code + PKCE (S256, token_endpoint_auth_method: "none") against `dash.cloudflare.com`.
// 2. Pasted API token created from Cloudflare's pre-filled permission template URL (verified before use and dropped).
//
// All `api.cloudflare.com` calls travel through the same-origin setup relay (`/api/cf-setup/*`) using the user's own
// bearer token because `api.cloudflare.com` rejects direct browser CORS preflight.
//
// Zero-secret bootstrap contract:
// - The browser never sends D1 SQL (`/query`) or Worker secrets (`/secrets`) through the relay.
// - The sync Worker applies its own D1 migrations and generates/stores its own signing secret on first start.
// - The Worker bundle's SHA-256 digests are verified in the browser before upload.
// - The vault's public Ed25519 root signing key (`OWNER_ROOT_SIGN_KEY`, produced by RightKit's Rust vault core)
//   is set as a plain-text Worker binding; `POST /v2/owner/claim` runs directly against the user's Worker as the
//   final setup step.

import { createStore, type Observable } from "./observable.js";

const CF_AUTHORIZE_URL = "https://dash.cloudflare.com/oauth2/auth";
const CF_TOKEN_URL = "https://dash.cloudflare.com/oauth2/token";
const CF_REVOKE_URL = "https://dash.cloudflare.com/oauth2/revoke";
const CF_TOKEN_TEMPLATE_BASE = "https://dash.cloudflare.com/profile/api-tokens";
/** Setup waits this long for Cloudflare to take a token back, then goes on. */
const REVOKE_TIMEOUT_MS = 5_000;
const PKCE_STORAGE_KEY = "rk.cf_setup.pkce.v1";
const HEX_64_RE = /^[0-9a-f]{64}$/;

/** Minimal dot-delimited OAuth scopes accepted by Cloudflare's OAuth scope registry for single-owner sync setup. */
export const CLOUDFLARE_SETUP_SCOPES: readonly string[] = Object.freeze([
  "account-settings.read",
  "memberships.read",
  "workers-scripts.write",
  "d1.write",
  "workers-r2.write",
]);

export type CloudflareSetupStep =
  | "idle"
  | "authorizing"
  | "choosing_account"
  | "connected"
  | "creating"
  | "done"
  | "failed";

export interface CloudflareAccountChoice {
  readonly id: string;
  readonly name: string;
}

export type CloudflareAuthMethod = "oauth" | "token";

export interface CloudflareSetupState {
  readonly step: CloudflareSetupStep;
  readonly busy: boolean;
  readonly error: string;
  readonly signInAddress: string;
  /** Populated only when `step === "choosing_account"` because the user has multiple Cloudflare accounts. */
  readonly accounts: readonly CloudflareAccountChoice[];
  /** Selected Cloudflare account label once `step === "connected"` (never holds credentials). */
  readonly selectedAccountName: string;
  /** Which sign-in path is active or completed (`"oauth"` or `"token"`), or `null` when idle. */
  readonly authMethod: CloudflareAuthMethod | null;
}

export interface CloudflareWorkerModulePart {
  /** Module filename in the Worker bundle (for example `"index.js"`, `"index_bg.js"`, `"index_bg.wasm"`). */
  readonly name: string;
  /** Content type (`"application/javascript+module"` or `"application/wasm"`). */
  readonly contentType: string;
  /** Raw bytes of the module part. */
  readonly content: Uint8Array;
  /** Expected lowercase 64-character SHA-256 hex digest verified before upload. */
  readonly sha256: string;
}

export interface CloudflareWorkerBundle {
  readonly mainModule: string;
  readonly compatibilityDate: string;
  readonly parts: readonly CloudflareWorkerModulePart[];
}

export interface CloudflareOwnerClaimInput {
  /** 64-char lowercase hex Ed25519 public root signing key produced by RightKit's Rust vault core. */
  readonly ownerRootSignKey: string;
  /** Signed root RosterEntry JSON (`seq = 1`) produced by RightKit's Rust vault core. */
  readonly entryJson: string;
}

export interface CloudflareSetupOptions {
  /** Same-origin relay base path (default `"/api/cf-setup"`). */
  readonly relayBasePath?: string;
  /** Cloudflare OAuth client ID (for PKCE sign-in). Leave empty to disable OAuth until a client is configured. */
  readonly oauthClientId: string;
  /** Registered OAuth redirect URI on the setup route (for example `https://vault.example.com/setup`). */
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
  /** Lazy loader returning the compiled Rust sync Worker bundle parts (with declared SHA-256 hashes). */
  readonly loadWorkerBundle: () => Promise<CloudflareWorkerBundle>;
  /**
   * Build-time SHA-256 hex hashes baked into the SRI-protected page (`{ [partName]: sha256Hex }`).
   * When supplied, every downloaded Worker part is verified against these page-baked hashes
   * (protecting against a tampered bundle manifest) rather than trusting the fetched manifest alone.
   */
  readonly expectedPartHashes?: Readonly<Record<string, string>>;
  /**
   * Optional callback that supplies the Rust vault core's root signing key + signed claim entry right after
   * account selection. When omitted, setup pauses at `step: "connected"` until the caller invokes
   * `provisionAndClaim(ownerClaim)` (allowing Cloudflare sign-in before master password / vault creation).
   */
  readonly prepareOwnerClaim?: () => Promise<CloudflareOwnerClaimInput>;
  /**
   * Proves that an already-claimed Worker at `signInAddress` belongs to THIS vault via a real
   * `/v2/device/challenge` -> `/v2/device/session` device sign-in handshake (never by replaying a roster entry).
   * Required to finish setup when a prior run succeeded at `POST /v2/owner/claim` but failed in `onClaimed`.
   */
  readonly verifyDeviceOwnership?: (signInAddress: string) => Promise<boolean>;
  /**
   * Optional callback invoked once `POST /v2/owner/claim` succeeds with the verified `signInAddress`
   * (for example to pin `syncOrigin` in the vault worker).
   */
  readonly onClaimed?: (signInAddress: string) => Promise<void>;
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
  /** Selects which Cloudflare account to use when `step === "choosing_account"`. */
  selectAccount(accountId: string): Promise<void>;
  /**
   * Provisions D1, R2, and the verified Worker bundle on the connected Cloudflare account, checks `/v2/sync/health`,
   * and executes `POST /v2/owner/claim` as the final step. Returns the verified `signInAddress`.
   */
  provisionAndClaim(ownerClaim: CloudflareOwnerClaimInput): Promise<string>;
  /** Completes an OAuth redirect callback if `url` carries `?code=...&state=...` or `?error=...`. */
  finishCallback(url: string): Promise<boolean>;
  /** Returns true if `url` carries an OAuth callback query parameter (`code` or `error`). */
  hasPendingCallback(url: string): boolean;
  /** Discards any in-memory token and resets to `idle`. */
  reset(): void;
  readonly tokenTemplateUrl: string;
}

function base64Url(bytes: Uint8Array): string {
  let binary = "";
  for (let i = 0; i < bytes.length; i++) binary += String.fromCharCode(bytes[i]!);
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

function toHexLower(bytes: Uint8Array): string {
  let out = "";
  for (let i = 0; i < bytes.length; i++) out += bytes[i]!.toString(16).padStart(2, "0");
  return out;
}

function randomBytes(length: number): Uint8Array {
  const out = new Uint8Array(length);
  crypto.getRandomValues(out);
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

/**
 * Verifies the SHA-256 digest of every part in a Worker bundle before upload.
 * When `expectedPartHashes` (baked into the SRI-protected page) is provided, every expected part
 * must be present, no unexpected parts are permitted, and every part's actual SHA-256 must match
 * the page-baked hash. Throws on any mismatch.
 */
export async function verifyWorkerBundleHashes(
  bundle: CloudflareWorkerBundle,
  expectedPartHashes?: Readonly<Record<string, string>>,
): Promise<void> {
  if (!bundle.mainModule || bundle.parts.length === 0) {
    throw new Error("Sync service bundle is empty.");
  }
  const seen = new Set<string>();
  for (const part of bundle.parts) {
    if (seen.has(part.name)) {
      throw new Error(`Sync service bundle lists duplicate part ${part.name}.`);
    }
    seen.add(part.name);
    const expected = expectedPartHashes ? expectedPartHashes[part.name] : part.sha256;
    if (!expected || !HEX_64_RE.test(expected)) {
      throw new Error(`Sync service bundle has an invalid or unexpected integrity hash for ${part.name}.`);
    }
    if (!HEX_64_RE.test(part.sha256) || part.sha256 !== expected) {
      throw new Error(`Sync service bundle integrity check failed for ${part.name}.`);
    }
    const copy = new Uint8Array(part.content.byteLength);
    copy.set(part.content);
    const actual = toHexLower(new Uint8Array(await crypto.subtle.digest("SHA-256", copy)));
    if (actual !== expected) {
      throw new Error(`Sync service bundle integrity check failed for ${part.name}.`);
    }
  }
  if (expectedPartHashes) {
    for (const expectedName of Object.keys(expectedPartHashes)) {
      if (!seen.has(expectedName)) {
        throw new Error(`Sync service bundle is missing required part ${expectedName}.`);
      }
    }
  }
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

function assertExactOrigin(res: Response, expectedOrigin: string): void {
  if (!res.url) return;
  let actualOrigin: string;
  try {
    actualOrigin = new URL(res.url).origin;
  } catch {
    throw new Error("Sync service answered from an unreadable origin.");
  }
  if (actualOrigin !== expectedOrigin) {
    throw new Error("Sync service redirected to an unexpected origin.");
  }
}

/**
 * Creates a `CloudflareSetup` controller implementing OAuth PKCE sign-in, token fallback, account selection when
 * multiple accounts exist, Worker bundle SHA-256 verification before upload, zero-secret D1/R2/Worker provisioning,
 * health verification, and final one-time owner claim pinned to `OWNER_ROOT_SIGN_KEY`.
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
    selectedAccountName: "",
    authMethod: null,
  });

  // Held in closure memory ONLY between connect/selectAccount and provisionAndClaim; never persisted.
  let pendingToken: string | null = null;
  let pendingAuthMethod: CloudflareAuthMethod | null = null;
  let selectedAccount: CloudflareAccountChoice | null = null;

  async function revokeOAuthToken(token: string | null, method: CloudflareAuthMethod | null): Promise<void> {
    if (!token || method !== "oauth" || !options.oauthClientId.trim()) return;
    try {
      await fetchImpl(CF_REVOKE_URL, {
        method: "POST",
        headers: { "Content-Type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({
          token,
          client_id: options.oauthClientId,
        }).toString(),
        redirect: "error",
        signal: AbortSignal.timeout(REVOKE_TIMEOUT_MS),
      });
    } catch {
      // Best-effort revocation: never fail an already-finished setup or leak token details.
    }
  }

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
      redirect: "error",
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

  async function probeHealthOnce(workerOrigin: string): Promise<{ ok: true; claimed: boolean } | null> {
    try {
      const res = await fetchImpl(`${workerOrigin}/v2/sync/health`, {
        method: "GET",
        redirect: "error",
      });
      assertExactOrigin(res, workerOrigin);
      if (res.ok) {
        const json = await parseJsonSafe<{ ok?: boolean; claimed?: boolean }>(res);
        if (json?.ok === true) {
          return { ok: true, claimed: json.claimed === true };
        }
      }
    } catch {
      // Unreachable or still propagating.
    }
    return null;
  }

  async function inspectExistingWorker(
    token: string,
    accountId: string,
    workerOrigin: string,
    ownerRootSignKey: string,
  ): Promise<"absent" | "unclaimed" | "claimed"> {
    const res = await fetchImpl(`${relayBase}/accounts/${accountId}/workers/scripts/${options.workerName}`, {
      method: "GET",
      headers: {
        Authorization: `Bearer ${token}`,
        Accept: "application/json",
      },
      redirect: "error",
    });
    if (res.status === 404) return "absent";
    if (!res.ok) {
      const data = await parseJsonSafe<CfEnvelope<unknown>>(res);
      throw new Error(cfErrorMessage(res.status, data, "Could not check whether the sync Worker already exists"));
    }

    // Worker already exists: check whether its workers.dev route is enabled.
    const subStatus = await relayJson<{ enabled?: boolean }>(
      token,
      "GET",
      `/accounts/${accountId}/workers/scripts/${options.workerName}/subdomain`,
    );
    if (subStatus.ok && subStatus.data?.result?.enabled === false) {
      // Address is off: inspect script bindings first so we NEVER modify an unrelated Worker or a
      // claimed server belonging to another vault whose owner disabled workers.dev.
      const settingsRes = await relayJson<{
        bindings?: ReadonlyArray<{ type?: string; name?: string; text?: string }>;
      }>(
        token,
        "GET",
        `/accounts/${accountId}/workers/scripts/${options.workerName}/settings`,
      );
      const bindings = settingsRes.ok ? (settingsRes.data?.result?.bindings ?? []) : [];
      const keyBinding = bindings.find((b) => b.type === "plain_text" && b.name === "OWNER_ROOT_SIGN_KEY");
      if (!settingsRes.ok || !keyBinding?.text || keyBinding.text !== ownerRootSignKey) {
        throw new Error(
          `A sync service named "${options.workerName}" already exists in this Cloudflare account and does not match this vault. Existing data and Worker code were not modified.`,
        );
      }
      // OWNER_ROOT_SIGN_KEY matches this vault: enable workers.dev without uploading anything yet,
      // then inspect health to confirm whether it is already claimed before deciding whether to upload.
      const en = await relayJson<unknown>(
        token,
        "POST",
        `/accounts/${accountId}/workers/scripts/${options.workerName}/subdomain`,
        { enabled: true },
      );
      if (!en.ok) {
        throw new Error(cfErrorMessage(en.status, en.data, "Could not enable the workers.dev address"));
      }
      const health = await waitForHealth(workerOrigin);
      return health.claimed ? "claimed" : "unclaimed";
    }

    // Address is enabled (or status unreadable): wait for live health before modifying anything.
    try {
      const health = await waitForHealth(workerOrigin);
      return health.claimed ? "claimed" : "unclaimed";
    } catch {
      throw new Error(
        `A sync service named "${options.workerName}" already exists and did not answer its health check. Existing data and Worker code were not modified.`,
      );
    }
  }

  async function uploadWorker(
    token: string,
    accountId: string,
    dbUuid: string,
    bundle: CloudflareWorkerBundle,
    ownerRootSignKey: string,
  ): Promise<void> {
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
        { type: "plain_text", name: "OWNER_ROOT_SIGN_KEY", text: ownerRootSignKey },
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
      redirect: "error",
    });
    const data = await parseJsonSafe<CfEnvelope<unknown>>(res);
    if (!res.ok || data?.success === false) {
      throw new Error(cfErrorMessage(res.status, data, "Could not upload the sync Worker"));
    }
  }

  async function waitForHealth(workerOrigin: string): Promise<{ claimed: boolean }> {
    for (let attempt = 0; attempt < healthAttempts; attempt++) {
      const probed = await probeHealthOnce(workerOrigin);
      if (probed) return { claimed: probed.claimed };
      if (attempt + 1 < healthAttempts && healthDelayMs > 0) {
        await new Promise((r) => setTimeout(r, healthDelayMs));
      }
    }
    throw new Error("The sync service was created, but its health check did not answer yet. Try again in a moment.");
  }

  async function runOwnerClaim(workerOrigin: string, entryJson: string): Promise<void> {
    let parsedEntry: unknown;
    try {
      parsedEntry = JSON.parse(entryJson);
    } catch {
      throw new Error("Owner claim entry from the vault core was not valid JSON.");
    }
    const res = await fetchImpl(`${workerOrigin}/v2/owner/claim`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Accept: "application/json",
      },
      body: JSON.stringify({ app: options.appId, entry: parsedEntry }),
      redirect: "error",
    });
    assertExactOrigin(res, workerOrigin);
    const json = await parseJsonSafe<{ outcome?: string; error?: { message?: string } }>(res);
    if (!res.ok || json?.outcome !== "claimed") {
      const detail = json?.error?.message ? `: ${json.error.message}` : "";
      throw new Error(`Could not claim ownership of the sync service (HTTP ${res.status})${detail}`);
    }
  }

  async function provisionAccount(
    token: string,
    method: CloudflareAuthMethod,
    account: CloudflareAccountChoice,
    ownerClaim: CloudflareOwnerClaimInput,
  ): Promise<string> {
    if (!HEX_64_RE.test(ownerClaim.ownerRootSignKey)) {
      pendingToken = null;
      pendingAuthMethod = null;
      selectedAccount = null;
      await revokeOAuthToken(token, method);
      throw new Error("Owner root signing key must be 64 lower-case hex characters.");
    }
    state.set({
      step: "creating",
      busy: true,
      error: "",
      signInAddress: "",
      accounts: [],
      selectedAccountName: account.name,
      authMethod: method,
    });
    try {
      // 1. Resolve workers.dev subdomain first so we can inspect any existing Worker's live health.
      const subRes = await relayJson<{ subdomain?: string }>(
        token,
        "GET",
        `/accounts/${account.id}/workers/subdomain`,
      );
      const subdomain = subRes.data?.result?.subdomain;
      if (!subRes.ok || !subdomain) {
        throw new Error(
          "Your Cloudflare account does not have a workers.dev subdomain yet. Claim one once in the Cloudflare dashboard under Workers & Pages, then retry.",
        );
      }
      const signInAddress = `https://${options.workerName}.${subdomain}.workers.dev`;

      // 2. Check existing Worker state:
      //    - "absent": fresh deploy.
      //    - "unclaimed": previous run did not finish claiming; safe to re-upload and claim.
      //    - "claimed": NEVER overwrite; prove this vault owns it via device sign-in challenge, then finish onClaimed.
      const existingState = await inspectExistingWorker(token, account.id, signInAddress, ownerClaim.ownerRootSignKey);
      if (existingState === "claimed") {
        const owns = options.verifyDeviceOwnership ? await options.verifyDeviceOwnership(signInAddress) : false;
        if (!owns) {
          throw new Error("This sync service has already been claimed by another vault.");
        }
        await options.onClaimed?.(signInAddress);
        state.set({
          step: "done",
          busy: false,
          error: "",
          signInAddress,
          accounts: [],
          selectedAccountName: account.name,
          authMethod: method,
        });
        return signInAddress;
      }

      // 3. Load the shipped Worker bundle and verify EVERY part's SHA-256 hash before upload.
      const bundle = await options.loadWorkerBundle();
      await verifyWorkerBundleHashes(bundle, options.expectedPartHashes);

      // 4. Create (or reuse) D1 database and R2 bucket (no SQL or secrets ever cross the relay).
      const dbUuid = await ensureD1Database(token, account.id);
      await ensureR2Bucket(token, account.id);

      // 5. Upload Worker module + bindings + public OWNER_ROOT_SIGN_KEY var.
      await uploadWorker(token, account.id, dbUuid, bundle, ownerClaim.ownerRootSignKey);

      // 6. Enable workers.dev subdomain on the script.
      const en = await relayJson<unknown>(
        token,
        "POST",
        `/accounts/${account.id}/workers/scripts/${options.workerName}/subdomain`,
        { enabled: true },
      );
      if (!en.ok) {
        throw new Error(cfErrorMessage(en.status, en.data, "Could not enable the workers.dev address"));
      }

      // 7. Health check triggers Worker self-migration + self-generated signing secret in D1.
      const health = await waitForHealth(signInAddress);
      if (health.claimed) {
        const owns = options.verifyDeviceOwnership ? await options.verifyDeviceOwnership(signInAddress) : false;
        if (!owns) {
          throw new Error("This sync service has already been claimed by another vault.");
        }
      } else {
        // 8. Final setup step: run the one-time owner claim signed by the vault's Rust root signing key.
        await runOwnerClaim(signInAddress, ownerClaim.entryJson);
      }
      await options.onClaimed?.(signInAddress);

      state.set({
        step: "done",
        busy: false,
        error: "",
        signInAddress,
        accounts: [],
        selectedAccountName: account.name,
        authMethod: method,
      });
      return signInAddress;
    } catch (err) {
      const message = err instanceof Error ? err.message : "Cloudflare setup failed.";
      state.set({
        step: "failed",
        busy: false,
        error: message,
        signInAddress: "",
        accounts: [],
        selectedAccountName: "",
        authMethod: method,
      });
      throw err instanceof Error ? err : new Error(message);
    } finally {
      pendingToken = null;
      pendingAuthMethod = null;
      selectedAccount = null;
      await revokeOAuthToken(token, method);
    }
  }

  async function finalizeAccountSelection(
    token: string,
    method: CloudflareAuthMethod,
    account: CloudflareAccountChoice,
  ): Promise<void> {
    if (options.prepareOwnerClaim) {
      let handedOver = false; // provisionAccount revokes the token itself
      try {
        const ownerClaim = await options.prepareOwnerClaim();
        handedOver = true;
        await provisionAccount(token, method, account, ownerClaim);
      } catch (err) {
        pendingToken = null;
        pendingAuthMethod = null;
        selectedAccount = null;
        if (!handedOver) await revokeOAuthToken(token, method);
        if (state.getState().step !== "failed") {
          state.set({
            step: "failed",
            busy: false,
            error: err instanceof Error ? err.message : "Cloudflare setup failed.",
            signInAddress: "",
            accounts: [],
            selectedAccountName: "",
            authMethod: method,
          });
        }
      }
      return;
    }
    pendingToken = token;
    pendingAuthMethod = method;
    selectedAccount = account;
    state.set({
      step: "connected",
      busy: false,
      error: "",
      signInAddress: "",
      accounts: [],
      selectedAccountName: account.name,
      authMethod: method,
    });
  }

  async function startWithToken(token: string, verifyUserToken: boolean): Promise<void> {
    const method: CloudflareAuthMethod = verifyUserToken ? "token" : "oauth";
    const priorToken = pendingToken;
    const priorMethod = pendingAuthMethod;
    pendingToken = null;
    pendingAuthMethod = null;
    selectedAccount = null;
    if (priorToken) void revokeOAuthToken(priorToken, priorMethod);
    state.set({
      step: "authorizing",
      busy: true,
      error: "",
      signInAddress: "",
      accounts: [],
      selectedAccountName: "",
      authMethod: method,
    });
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
        pendingAuthMethod = method;
        state.set({
          step: "choosing_account",
          busy: false,
          error: "",
          signInAddress: "",
          accounts: choices,
          selectedAccountName: "",
          authMethod: method,
        });
        return;
      }

      await finalizeAccountSelection(token, method, choices[0]!);
    } catch (err) {
      pendingToken = null;
      pendingAuthMethod = null;
      selectedAccount = null;
      await revokeOAuthToken(token, method);
      state.set({
        step: "failed",
        busy: false,
        error: err instanceof Error ? err.message : "Cloudflare setup failed.",
        signInAddress: "",
        accounts: [],
        selectedAccountName: "",
        authMethod: method,
      });
    }
  }

  return {
    subscribe: state.subscribe,
    getState: state.getState,
    tokenTemplateUrl,

    hasPendingCallback(callbackUrl: string): boolean {
      try {
        const parsed = new URL(callbackUrl);
        return parsed.searchParams.has("code") || parsed.searchParams.has("error");
      } catch {
        return false;
      }
    },

    reset(): void {
      const tok = pendingToken;
      const method = pendingAuthMethod;
      pendingToken = null;
      pendingAuthMethod = null;
      selectedAccount = null;
      if (tok) void revokeOAuthToken(tok, method);
      state.set({
        step: "idle",
        busy: false,
        error: "",
        signInAddress: "",
        accounts: [],
        selectedAccountName: "",
        authMethod: null,
      });
    },

    async connect(): Promise<void> {
      const priorToken = pendingToken;
      const priorMethod = pendingAuthMethod;
      pendingToken = null;
      pendingAuthMethod = null;
      selectedAccount = null;
      if (priorToken) void revokeOAuthToken(priorToken, priorMethod);
      if (!options.oauthClientId.trim()) {
        state.set({
          step: "failed",
          busy: false,
          error: "Cloudflare sign-in is not configured in this build. Use a Cloudflare API token instead.",
          signInAddress: "",
          accounts: [],
          selectedAccountName: "",
          authMethod: "oauth",
        });
        return;
      }
      state.set({
        step: "authorizing",
        busy: true,
        error: "",
        signInAddress: "",
        accounts: [],
        selectedAccountName: "",
        authMethod: "oauth",
      });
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
          selectedAccountName: "",
          authMethod: "oauth",
        });
      }
    },

    async selectAccount(accountId: string): Promise<void> {
      const token = pendingToken;
      const method = pendingAuthMethod ?? "oauth";
      const current = state.getState();
      if (!token || current.step !== "choosing_account") {
        state.set({
          step: "failed",
          busy: false,
          error: "Sign-in session expired. Start again.",
          signInAddress: "",
          accounts: [],
          selectedAccountName: "",
          authMethod: method,
        });
        return;
      }
      const chosen = current.accounts.find((a) => a.id === accountId);
      if (!chosen) {
        pendingToken = null;
        pendingAuthMethod = null;
        await revokeOAuthToken(token, method);
        state.set({
          step: "failed",
          busy: false,
          error: "Unknown Cloudflare account selected.",
          signInAddress: "",
          accounts: [],
          selectedAccountName: "",
          authMethod: method,
        });
        return;
      }
      pendingToken = null;
      pendingAuthMethod = null;
      await finalizeAccountSelection(token, method, chosen);
    },

    async provisionAndClaim(ownerClaim: CloudflareOwnerClaimInput): Promise<string> {
      const token = pendingToken;
      const method = pendingAuthMethod ?? "oauth";
      const account = selectedAccount;
      if (!token || !account || state.getState().step !== "connected") {
        const msg = "Cloudflare connection expired. Connect Cloudflare again.";
        state.set({
          step: "failed",
          busy: false,
          error: msg,
          signInAddress: "",
          accounts: [],
          selectedAccountName: "",
          authMethod: null,
        });
        throw new Error(msg);
      }
      return provisionAccount(token, method, account, ownerClaim);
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
        state.set({
          step: "failed",
          busy: false,
          error: `Cloudflare sign-in was cancelled: ${desc}`,
          signInAddress: "",
          accounts: [],
          selectedAccountName: "",
          authMethod: "oauth",
        });
        return true;
      }

      if (!rawSaved) {
        state.set({
          step: "failed",
          busy: false,
          error: "Sign-in session expired. Start again.",
          signInAddress: "",
          accounts: [],
          selectedAccountName: "",
          authMethod: "oauth",
        });
        return true;
      }

      let saved: { verifier?: string; state?: string };
      try {
        saved = JSON.parse(rawSaved) as { verifier?: string; state?: string };
      } catch {
        state.set({
          step: "failed",
          busy: false,
          error: "Sign-in session was unreadable. Start again.",
          signInAddress: "",
          accounts: [],
          selectedAccountName: "",
          authMethod: "oauth",
        });
        return true;
      }

      if (!saved.verifier || !saved.state || saved.state !== returnedState) {
        state.set({
          step: "failed",
          busy: false,
          error: "Cloudflare sign-in state did not match. Start again.",
          signInAddress: "",
          accounts: [],
          selectedAccountName: "",
          authMethod: "oauth",
        });
        return true;
      }

      state.set({
        step: "authorizing",
        busy: true,
        error: "",
        signInAddress: "",
        accounts: [],
        selectedAccountName: "",
        authMethod: "oauth",
      });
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
          redirect: "error",
        });
        const tokJson = await parseJsonSafe<{ access_token?: string; error_description?: string; error?: string }>(tokRes);
        if (!tokRes.ok || !tokJson?.access_token) {
          const reason = tokJson?.error_description || tokJson?.error || `HTTP ${tokRes.status}`;
          state.set({
            step: "failed",
            busy: false,
            error: `Cloudflare token exchange failed: ${reason}`,
            signInAddress: "",
            accounts: [],
            selectedAccountName: "",
            authMethod: "oauth",
          });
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
          selectedAccountName: "",
          authMethod: "oauth",
        });
        return true;
      }

      await startWithToken(accessToken, false);
      return true;
    },

    async connectWithToken(rawToken: string): Promise<void> {
      const token = rawToken.trim();
      if (token.length < 10) {
        state.set({
          step: "failed",
          busy: false,
          error: "Paste a valid Cloudflare API token.",
          signInAddress: "",
          accounts: [],
          selectedAccountName: "",
          authMethod: "token",
        });
        return;
      }
      await startWithToken(token, true);
    },
  };
}
