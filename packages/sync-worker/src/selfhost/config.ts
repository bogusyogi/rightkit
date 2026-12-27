import { MAX_SHARDS } from '../env.js';

/** The process environment, as the self-hosted build reads it. */
export type SourceEnv = Readonly<Record<string, string | undefined>>;

/** A refused configuration. The message names the setting, never its value. */
export class ConfigRefused extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'ConfigRefused';
  }
}

export interface SelfHostConfig {
  dataDir: string;
  host: string;
  port: number;
  /** The origin clients address: https, or http for a loopback host. Recovery proofs bind to it. */
  publicOrigin: string;
  shardCount: number;
  compactEveryMs: number;
  /** The header the proxy puts the client address in, in lower case. */
  clientIpHeader?: string;
  migrationsDir: string;
}

/** Worker settings passed through from the environment (the same names as wrangler.toml [vars] and secrets). */
const WORKER_KEYS = [
  'SYNC_JWT_SECRET',
  'SYNC_JWT_SECRET_PREVIOUS',
  'ALLOWED_APPS',
  'CF_PLAN',
  'MAX_SAVE_RECORDS',
  'RATE_LIMIT_PER_MINUTE',
  'ACCOUNT_STORAGE_CAP_BYTES',
  'FILE_STORAGE_CAP_BYTES',
  'TOMBSTONE_COMPACT_DAYS',
  'BLOB_SPILL_BYTES',
  'WEB_ORIGINS',
  'RECOVERY_APP',
  'REQUIRE_ED25519',
  'DEPLOYMENT_MODE',
  'OWNER_ACCOUNT_ID',
  'ENROLMENT_CLAIM_SECRET',
] as const;

const LOOPBACK = new Set(['localhost', '127.0.0.1', '[::1]']);
/** Bind addresses that stay on this machine; SELFHOST_HOST takes an IPv6 address without brackets. */
const LOOPBACK_BIND = new Set(['localhost', '127.0.0.1', '::1', '[::1]']);
const HOUR_MS = 3600_000;

/** The Worker settings present in the source, by name. Shard bindings and BLOBS are added by the store. */
export function passthroughEnv(source: SourceEnv): Record<string, string> {
  const out: Record<string, string> = {};
  for (const key of WORKER_KEYS) {
    const value = source[key];
    if (value !== undefined) out[key] = value;
  }
  return out;
}

function required(source: SourceEnv, name: string): string {
  const value = (source[name] ?? '').trim();
  if (value === '') throw new ConfigRefused(`${name} is required`);
  return value;
}

function integerIn(raw: string | undefined, fallback: number, min: number, max: number, name: string): number {
  if (raw === undefined || raw.trim() === '') return fallback;
  const n = Number(raw);
  if (!Number.isSafeInteger(n) || n < min || n > max) throw new ConfigRefused(`${name} must be an integer from ${min} to ${max}`);
  return n;
}

/** https, or http for a loopback host; a bare origin with no path, query or credentials. */
export function parsePublicOrigin(raw: string): string {
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    throw new ConfigRefused('SELFHOST_PUBLIC_ORIGIN must be a URL');
  }
  if (url.pathname !== '/' || url.search !== '' || url.hash !== '' || url.username !== '' || url.password !== '') {
    throw new ConfigRefused('SELFHOST_PUBLIC_ORIGIN must be an origin with no path, query or credentials');
  }
  const loopback = LOOPBACK.has(url.hostname.toLowerCase());
  if (url.protocol !== 'https:' && !(url.protocol === 'http:' && loopback)) {
    throw new ConfigRefused('SELFHOST_PUBLIC_ORIGIN must use https (http is allowed only for a loopback host)');
  }
  return url.origin;
}

/**
 * Reads and checks the self-hosted configuration. Refuses (throws ConfigRefused) rather than starting with a setting
 * that would be unsafe: a short signing secret, no allowed app, or REQUIRE_ED25519=false with a public origin or a
 * bind address that is not loopback.
 */
export function readSelfHostConfig(source: SourceEnv, migrationsDir: string): SelfHostConfig {
  const dataDir = required(source, 'SELFHOST_DATA_DIR');
  const host = (source.SELFHOST_HOST ?? '').trim() || '127.0.0.1';
  const port = integerIn(source.SELFHOST_PORT, 8787, 0, 65535, 'SELFHOST_PORT');
  const publicOrigin = parsePublicOrigin(required(source, 'SELFHOST_PUBLIC_ORIGIN'));
  if (required(source, 'SYNC_JWT_SECRET').length < 32) {
    throw new ConfigRefused('SYNC_JWT_SECRET must be at least 32 characters');
  }
  required(source, 'ALLOWED_APPS');
  const deploymentMode = (source.DEPLOYMENT_MODE ?? '').trim().toLowerCase();
  if (deploymentMode !== '' && deploymentMode !== 'multi-tenant' && deploymentMode !== 'single-owner') {
    throw new ConfigRefused('DEPLOYMENT_MODE must be "multi-tenant" or "single-owner"');
  }
  const shardCount = integerIn(source.SHARD_COUNT, 1, 1, MAX_SHARDS, 'SHARD_COUNT');
  const compactHours = integerIn(source.SELFHOST_COMPACT_HOURS, 24, 1, 24 * 31, 'SELFHOST_COMPACT_HOURS');
  const clientIpHeader = (source.SELFHOST_CLIENT_IP_HEADER ?? '').trim().toLowerCase();
  if (clientIpHeader !== '' && !/^[a-z0-9-]{1,64}$/.test(clientIpHeader)) {
    throw new ConfigRefused('SELFHOST_CLIENT_IP_HEADER must be a header name');
  }
  const requireEd25519 = (source.REQUIRE_ED25519 ?? '').trim().toLowerCase() !== 'false';
  if (!requireEd25519 && !LOOPBACK.has(new URL(publicOrigin).hostname.toLowerCase())) {
    throw new ConfigRefused('REQUIRE_ED25519=false is for local development: SELFHOST_PUBLIC_ORIGIN must be a loopback host');
  }
  // The dev-host guard sees only the public origin, so the socket itself must also be loopback-only.
  if (!requireEd25519 && !LOOPBACK_BIND.has(host.toLowerCase())) {
    throw new ConfigRefused('REQUIRE_ED25519=false is for local development: SELFHOST_HOST must be a loopback address');
  }
  return {
    dataDir,
    host,
    port,
    publicOrigin,
    shardCount,
    compactEveryMs: compactHours * HOUR_MS,
    ...(clientIpHeader === '' ? {} : { clientIpHeader }),
    migrationsDir,
  };
}
