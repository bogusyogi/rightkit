export interface Env {
  /**
   * Shard databases DB_0 .. DB_{SHARD_COUNT-1}. Each (app, account) lives in exactly one, chosen by
   * a stable hash (src/shards.ts). The index signature types every DB_<n> binding.
   */
  [binding: `DB_${number}`]: D1Database | undefined;
  /** Number of shard databases in use (default 1, at most 64). Changing it needs a data migration. */
  SHARD_COUNT?: string;
  /** 'free' (default) or 'paid': picks the default save size and per-invocation query budget. */
  CF_PLAN?: string;
  /** Explicit override of the maximum records per save (1..100). */
  MAX_SAVE_RECORDS?: string;
  /** R2 bucket for ciphertext bodies above BLOB_SPILL_BYTES. Optional: without it large bodies are refused. */
  BLOBS?: R2Bucket;
  /** HS256 key shared with the account backend (secret). */
  SYNC_JWT_SECRET: string;
  /** Previous key, accepted during rotation (secret, optional). */
  SYNC_JWT_SECRET_PREVIOUS?: string;
  /** Comma-separated app ids allowed to use this worker. */
  ALLOWED_APPS: string;
  RATE_LIMIT_PER_MINUTE?: string;
  ACCOUNT_STORAGE_CAP_BYTES?: string;
  TOMBSTONE_COMPACT_DAYS?: string;
  BLOB_SPILL_BYTES?: string;
  /** Bytes of sealed attachments one account may hold (default 1 GiB). */
  FILE_STORAGE_CAP_BYTES?: string;
  /** Comma-separated exact web origins allowed to call /v2 from a browser (CORS). Absent: no CORS headers. */
  WEB_ORIGINS?: string;
  /** App id of the accounts served by /v2/recovery (default 'rightpass'); must be in ALLOWED_APPS. */
  RECOVERY_APP?: string;
  /** When not explicitly 'false', refuse v2 writes if the runtime lacks WebCrypto Ed25519 verification (RP-C10/C11). */
  REQUIRE_ED25519?: string;
  /** 'multi-tenant' (default) or 'single-owner' (one D1 database, one R2 bucket, one claimed owner account). */
  DEPLOYMENT_MODE?: string;
  /** Optional pinned account id for a single-owner deployment. When set, only this account id may claim or sync. */
  OWNER_ACCOUNT_ID?: string;
  /** Deploy-time one-time claim secret (Worker secret) required for POST /v2/owner/claim on a fresh single-owner deployment. */
  ENROLMENT_CLAIM_SECRET?: string;
}

export type DeploymentMode = 'multi-tenant' | 'single-owner';

export interface Config {
  allowedApps: ReadonlySet<string>;
  webOrigins: ReadonlySet<string>;
  recoveryApp: string;
  requireEd25519: boolean;
  deploymentMode: DeploymentMode;
  ownerAccountId?: string;
  rateLimitPerMinute: number;
  storageCapBytes: number;
  fileCapBytes: number;
  tombstoneCompactDays: number;
  blobSpillBytes: number;
  shardCount: number;
  plan: 'free' | 'paid';
  maxSaveRecords: number;
  /** D1 statements one Worker invocation may run (Cloudflare: 50 free, 1,000 paid), minus headroom. */
  queryBudget: number;
}

export const PROTOCOL = 'rightkit-sync-http/1';
export const MAX_BATCH = 100;
export const MAX_SHARDS = 64;
/** Default save size per plan: a save costs about N + 8 D1 statements and free allows 50 per invocation. */
export const FREE_MAX_SAVE = 40;
/** Single-owner free-plan cap leaves room for the owner-lock admission query and a concurrent-writer re-read inside 50 D1 statements. */
export const SINGLE_OWNER_FREE_MAX_SAVE = 35;
export const PAID_MAX_SAVE = 100;
export const FREE_QUERY_BUDGET = 50;
export const PAID_QUERY_BUDGET = 1000;
export const MAX_CHANGES_LIMIT = 200;
export const MAX_RECORD_BYTES = 1_048_576;
export const MAX_BODY_BYTES = 8 * 1_048_576;
export const PAGE_BYTE_BUDGET = 4 * 1_048_576;
export const MAX_ZONES_PER_ACCOUNT = 16;
export const RATE_WINDOW_MS = 60_000;
export const MAX_TOKEN_LIFETIME_S = 24 * 3600;
export const ERASE_MARKER_TTL_MS = 7 * 24 * 3600 * 1000;

function int(value: string | undefined, fallback: number, min: number): number {
  if (value === undefined || value === '') return fallback;
  const n = Number(value);
  return Number.isSafeInteger(n) && n >= min ? n : fallback;
}

const LOOPBACK_CORS_HOSTS = new Set(['localhost', '127.0.0.1', '[::1]']);

/**
 * Parse one bare origin (`https://...`, or `http://` for loopback hosts only) with no path, query, fragment,
 * credentials, or wildcard. Returns the canonical `url.origin`, or null when invalid.
 */
function parseAllowedOrigin(raw: string): string | null {
  if (raw === '' || raw === '*' || raw === 'null') return null;
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    return null;
  }
  if (url.origin !== raw) return null;
  if (url.pathname !== '/' || url.search !== '' || url.hash !== '' || url.username !== '' || url.password !== '') {
    return null;
  }
  const loopback = LOOPBACK_CORS_HOSTS.has(url.hostname.toLowerCase());
  if (url.protocol !== 'https:' && !(url.protocol === 'http:' && loopback)) return null;
  return url.origin;
}

function parseWebOrigins(raw: string | undefined, mode: DeploymentMode): ReadonlySet<string> {
  const parts = (raw ?? '')
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean);
  if (parts.length === 0) return new Set();
  // Single-owner deployments allow at most one exact web-vault origin; fail closed on wildcards or multi-origin lists.
  if (mode === 'single-owner' && parts.length !== 1) return new Set();
  const valid = new Set<string>();
  for (const part of parts) {
    const parsed = parseAllowedOrigin(part);
    if (parsed === null) {
      if (mode === 'single-owner') return new Set();
      continue;
    }
    valid.add(parsed);
  }
  return valid;
}

function parseDeploymentMode(raw: string | undefined): DeploymentMode {
  const normalized = (raw ?? '').trim().toLowerCase();
  if (normalized === '' || normalized === 'multi-tenant') return 'multi-tenant';
  if (normalized === 'single-owner') return 'single-owner';
  // Content-free; the router logs only the error class name.
  const err = new Error('DEPLOYMENT_MODE must be "multi-tenant" or "single-owner"');
  err.name = 'DeploymentConfigError';
  throw err;
}

export function config(env: Env): Config {
  const plan = (env.CF_PLAN ?? '').trim().toLowerCase() === 'paid' ? 'paid' : 'free';
  const deploymentMode = parseDeploymentMode(env.DEPLOYMENT_MODE);
  const ownerAccountId = (env.OWNER_ACCOUNT_ID ?? '').trim() || undefined;
  const defaultMaxSave =
    plan === 'paid'
      ? PAID_MAX_SAVE
      : deploymentMode === 'single-owner'
        ? SINGLE_OWNER_FREE_MAX_SAVE
        : FREE_MAX_SAVE;
  return {
    allowedApps: new Set(
      (env.ALLOWED_APPS ?? '')
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean),
    ),
    webOrigins: parseWebOrigins(env.WEB_ORIGINS, deploymentMode),
    recoveryApp: (env.RECOVERY_APP ?? '').trim() || 'rightpass',
    requireEd25519: (env.REQUIRE_ED25519 ?? '').trim().toLowerCase() !== 'false',
    deploymentMode,
    ...(ownerAccountId === undefined ? {} : { ownerAccountId }),
    rateLimitPerMinute: int(env.RATE_LIMIT_PER_MINUTE, 1200, 1),
    storageCapBytes: int(env.ACCOUNT_STORAGE_CAP_BYTES, 52_428_800, 0),
    fileCapBytes: int(env.FILE_STORAGE_CAP_BYTES, 1_073_741_824, 0),
    tombstoneCompactDays: int(env.TOMBSTONE_COMPACT_DAYS, 90, 1),
    blobSpillBytes: int(env.BLOB_SPILL_BYTES, 65_536, 1),
    shardCount: deploymentMode === 'single-owner' ? 1 : Math.min(int(env.SHARD_COUNT, 1, 1), MAX_SHARDS),
    plan,
    maxSaveRecords: Math.min(int(env.MAX_SAVE_RECORDS, defaultMaxSave, 1), MAX_BATCH),
    queryBudget: plan === 'paid' ? PAID_QUERY_BUDGET : FREE_QUERY_BUDGET,
  };
}
