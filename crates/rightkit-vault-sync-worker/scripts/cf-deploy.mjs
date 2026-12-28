#!/usr/bin/env node
/**
 * One-command Cloudflare single-owner deployment, upgrade, rollback, and ciphertext backup/restore CLI
 * for `rightkit-vault-sync-worker` (Rust `wasm32-unknown-unknown` Worker packaged by `package-worker.mjs`),
 * parameterized by an app config file (e.g. Ward's `deploy/cloudflare/ward-cloudflare.json`).
 *
 * All Worker and deployment logic lives here in RightKit; consuming apps pass naming and defaults only.
 *
 * Commands:
 *   deploy    --config <app.json> [--bundle <dir> | --main <index.js>]
 *             [--domain <example.com> | --api-origin <url> --vault-origin <url> | --workers-dev]
 *             [--state-dir <dir>] [--worker-name <name>] [--db-name <name>] [--bucket-name <name>]
 *             [--claim-file <path>] [--wrangler-bin <path>] [--dry-run]
 *   upgrade   --config <app.json> --state-dir <dir> [--bundle <dir> | --main <index.js>] [--wrangler-bin <path>] [--dry-run]
 *   rollback  --config <app.json> --state-dir <dir> [--version-id <id>] [--wrangler-bin <path>] [--dry-run]
 *   backup    --config <app.json> --state-dir <dir> --out <backup-dir> [--wrangler-bin <path>] [--dry-run]
 *   restore   --config <app.json> --state-dir <dir> --in <backup-dir> [--wrangler-bin <path>] [--dry-run]
 */

import { execFileSync } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  ALL_STATE_TABLES as BACKUP_STATE_TABLES,
  generateRestoreSql,
  verifyBackup,
  writeBackupArchive,
} from './backup.mjs';

const CRATE_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const REPO_ROOT = resolve(CRATE_ROOT, '..', '..');
const MIGRATIONS_DIR = join(CRATE_ROOT, 'migrations');
const DEFAULT_BUNDLE_ENTRY = join(CRATE_ROOT, 'build', 'index.js');

function readCrateVersion(crateRoot = CRATE_ROOT) {
  const cargoToml = readFileSync(join(crateRoot, 'Cargo.toml'), 'utf8');
  const match = /^version\s*=\s*"([^"]+)"/m.exec(cargoToml);
  return match ? match[1] : '0.1.0';
}

const WORKER_VERSION = readCrateVersion();

const NAME_RE = /^[a-z0-9][a-z0-9-]{1,62}$/;
const APP_ID_RE = /^[a-z0-9][a-z0-9._-]{0,63}$/;
const DOMAIN_RE = /^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$/;
const SUBDOMAIN_RE = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/;
const LOOPBACK_HOSTS = new Set(['localhost', '127.0.0.1', '[::1]']);

/** Cloudflare D1 rejects large `UNION ALL` queries (code 7500); keep emptiness checks to <= 4 tables per query. */
export const D1_EMPTINESS_CHUNK_SIZE = 4;

/** Generous per-page stdout capture ceiling (64 MiB) so paged D1 exports never hit ENOBUFS. */
export const DEFAULT_MAX_BUFFER = 64 * 1024 * 1024;

export const BACKUP_TABLE_SPECS = [
  { name: 'v2_deployment_owner', orderBy: 'singleton ASC', sortKeys: ['singleton'], pageSize: 200 },
  { name: 'v2_roster', orderBy: 'app ASC, account_id ASC, seq ASC', sortKeys: ['app', 'account_id', 'seq'], pageSize: 200 },
  { name: 'v2_devices', orderBy: 'app ASC, account_id ASC, device ASC', sortKeys: ['app', 'account_id', 'device'], pageSize: 200 },
  { name: 'v2_log', orderBy: 'app ASC, account_id ASC, seq ASC', sortKeys: ['app', 'account_id', 'seq'], pageSize: 10 },
  { name: 'v2_recovery', orderBy: 'app ASC, account_id ASC', sortKeys: ['app', 'account_id'], pageSize: 200 },
  { name: 'zones', orderBy: 'app ASC, account_id ASC, zone ASC', sortKeys: ['app', 'account_id', 'zone'], pageSize: 200 },
  { name: 'records', orderBy: 'app ASC, account_id ASC, zone ASC, name ASC', sortKeys: ['app', 'account_id', 'zone', 'name'], pageSize: 10 },
  { name: 'erased_accounts', orderBy: 'app ASC, account_id ASC', sortKeys: ['app', 'account_id'], pageSize: 200 },
];

export const ALL_STATE_TABLES = BACKUP_STATE_TABLES;

export function validateOrigin(raw, label) {
  if (typeof raw !== 'string' || raw.trim() === '') {
    throw new Error(`${label} is required`);
  }
  const value = raw.trim();
  if (value === '*' || value === 'null') {
    throw new Error(`${label} must be an exact origin, never '*' or 'null'`);
  }
  let url;
  try {
    url = new URL(value);
  } catch {
    throw new Error(`${label} must be a valid URL`);
  }
  if (url.origin !== value || url.pathname !== '/' || url.search !== '' || url.hash !== '' || url.username !== '' || url.password !== '') {
    throw new Error(`${label} must be a bare origin with no path, query, fragment, or credentials`);
  }
  const isLoopback = LOOPBACK_HOSTS.has(url.hostname.toLowerCase());
  if (url.protocol !== 'https:' && !(url.protocol === 'http:' && isLoopback)) {
    throw new Error(`${label} must use https:// (http:// is allowed only for loopback)`);
  }
  return url.origin;
}

export function validateOrigins({ domain, apiOrigin, vaultOrigin, workersDev, apiSubdomain = 'api', vaultSubdomain = 'vault' }) {
  let resolvedApi = apiOrigin ? validateOrigin(apiOrigin, 'apiOrigin') : undefined;
  let resolvedVault = vaultOrigin ? validateOrigin(vaultOrigin, 'vaultOrigin') : undefined;
  let customApiHost;

  if (domain) {
    const cleanDomain = domain.trim().toLowerCase();
    if (!DOMAIN_RE.test(cleanDomain)) {
      throw new Error(`--domain must be a valid DNS domain name (got "${domain}")`);
    }
    if (!SUBDOMAIN_RE.test(apiSubdomain) || !SUBDOMAIN_RE.test(vaultSubdomain)) {
      throw new Error('apiSubdomain and vaultSubdomain must be valid DNS labels');
    }
    if (apiSubdomain === vaultSubdomain) {
      throw new Error('apiSubdomain and vaultSubdomain must be separate origins');
    }
    customApiHost = `${apiSubdomain}.${cleanDomain}`;
    resolvedApi = resolvedApi ?? `https://${customApiHost}`;
    resolvedVault = resolvedVault ?? `https://${vaultSubdomain}.${cleanDomain}`;
  }

  if (!resolvedApi && !workersDev) {
    throw new Error('pass --domain <example.com>, --api-origin <https://api.example.com>, or --workers-dev');
  }
  if (resolvedApi && resolvedVault && resolvedApi === resolvedVault) {
    throw new Error('API origin and web vault origin must be separate origins (api. vs vault.)');
  }

  return {
    apiOrigin: resolvedApi,
    vaultOrigin: resolvedVault,
    customApiHost,
    workersDev: Boolean(workersDev),
  };
}

export function loadAppConfig(configPath) {
  const raw = JSON.parse(readFileSync(configPath, 'utf8'));
  if (!raw || typeof raw !== 'object' || raw.schema !== 'rightkit-sync-cf-config/1') {
    throw new Error(`unsupported app config schema in ${configPath} (expected "rightkit-sync-cf-config/1")`);
  }
  if (typeof raw.appId !== 'string' || !APP_ID_RE.test(raw.appId)) {
    throw new Error('app config requires valid appId');
  }
  const recoveryApp = typeof raw.recoveryApp === 'string' && APP_ID_RE.test(raw.recoveryApp) ? raw.recoveryApp : raw.appId;
  const allowedApps = Array.isArray(raw.allowedApps) && raw.allowedApps.length > 0 ? raw.allowedApps : [raw.appId];
  for (const app of allowedApps) {
    if (typeof app !== 'string' || !APP_ID_RE.test(app)) throw new Error(`invalid app id "${String(app)}" in allowedApps`);
  }
  if (!allowedApps.includes(recoveryApp)) {
    throw new Error('recoveryApp must be listed in allowedApps');
  }
  const d = raw.defaults ?? {};
  const workerName = String(d.workerName ?? `${raw.appId}-sync-api`);
  const d1DatabaseName = String(d.d1DatabaseName ?? `${raw.appId}-sync-db`);
  const r2BucketName = String(d.r2BucketName ?? `${raw.appId}-sync-blobs`);
  for (const [label, val] of [
    ['workerName', workerName],
    ['d1DatabaseName', d1DatabaseName],
    ['r2BucketName', r2BucketName],
  ]) {
    if (!NAME_RE.test(val)) throw new Error(`invalid ${label} "${val}" (use lowercase letters, digits, hyphens)`);
  }
  return {
    productName: String(raw.productName ?? raw.appId),
    appId: raw.appId,
    recoveryApp,
    allowedApps,
    defaults: {
      workerName,
      d1DatabaseName,
      r2BucketName,
      webPagesProjectName: String(d.webPagesProjectName ?? `${raw.appId}-web-vault`),
      apiSubdomain: String(d.apiSubdomain ?? 'api'),
      vaultSubdomain: String(d.vaultSubdomain ?? 'vault'),
      cfPlan: d.cfPlan === 'paid' ? 'paid' : 'free',
      maxSaveRecords: Number.isSafeInteger(d.maxSaveRecords) ? d.maxSaveRecords : 35,
      rateLimitPerMinute: Number.isSafeInteger(d.rateLimitPerMinute) ? d.rateLimitPerMinute : 1200,
      accountStorageCapBytes: Number.isSafeInteger(d.accountStorageCapBytes) ? d.accountStorageCapBytes : 262_144_000,
      fileStorageCapBytes: Number.isSafeInteger(d.fileStorageCapBytes) ? d.fileStorageCapBytes : 1_073_741_824,
      blobSpillBytes: Number.isSafeInteger(d.blobSpillBytes) ? d.blobSpillBytes : 65_536,
    },
  };
}

function tomlString(v) {
  return JSON.stringify(String(v));
}

export function resolveBundleMainPath(flags = {}) {
  if (typeof flags.main === 'string' && flags.main.trim() !== '') {
    return resolve(flags.main);
  }
  if (typeof flags.bundle === 'string' && flags.bundle.trim() !== '') {
    return join(resolve(flags.bundle), 'index.js');
  }
  return DEFAULT_BUNDLE_ENTRY;
}

export function renderSingleOwnerWranglerToml({
  appConfig,
  workerName,
  d1DatabaseName,
  d1DatabaseId,
  r2BucketName,
  vaultOrigin,
  customApiHost,
  workersDev,
  mainPath = DEFAULT_BUNDLE_ENTRY,
  migrationsDir = MIGRATIONS_DIR,
}) {
  const lines = [
    '# Generated by rightkit-vault-sync-worker scripts/cf-deploy.mjs (single-owner profile).',
    '# Secrets (SYNC_JWT_SECRET, ENROLMENT_CLAIM_SECRET) are uploaded via `wrangler secret put` and never written here.',
    `name = ${tomlString(workerName)}`,
    `main = ${tomlString(mainPath)}`,
    'compatibility_date = "2026-04-01"',
    `workers_dev = ${workersDev ? 'true' : 'false'}`,
    'preview_urls = false',
    '',
  ];

  if (customApiHost) {
    lines.push('[[routes]]', `pattern = ${tomlString(customApiHost)}`, 'custom_domain = true', '');
  }

  lines.push(
    '[triggers]',
    'crons = ["17 3 * * *"]',
    '',
    '[[d1_databases]]',
    'binding = "DB_0"',
    `database_name = ${tomlString(d1DatabaseName)}`,
    `database_id = ${tomlString(d1DatabaseId)}`,
    `migrations_dir = ${tomlString(migrationsDir)}`,
    '',
    '[[r2_buckets]]',
    'binding = "BLOBS"',
    `bucket_name = ${tomlString(r2BucketName)}`,
    '',
    '[vars]',
    'DEPLOYMENT_MODE = "single-owner"',
    `CF_PLAN = ${tomlString(appConfig.defaults.cfPlan)}`,
    `MAX_SAVE_RECORDS = ${tomlString(appConfig.defaults.maxSaveRecords)}`,
    `ALLOWED_APPS = ${tomlString(appConfig.allowedApps.join(','))}`,
    `RECOVERY_APP = ${tomlString(appConfig.recoveryApp)}`,
    `RATE_LIMIT_PER_MINUTE = ${tomlString(appConfig.defaults.rateLimitPerMinute)}`,
    `ACCOUNT_STORAGE_CAP_BYTES = ${tomlString(appConfig.defaults.accountStorageCapBytes)}`,
    `FILE_STORAGE_CAP_BYTES = ${tomlString(appConfig.defaults.fileStorageCapBytes)}`,
    `BLOB_SPILL_BYTES = ${tomlString(appConfig.defaults.blobSpillBytes)}`,
  );

  if (vaultOrigin) {
    lines.push(`WEB_ORIGINS = ${tomlString(vaultOrigin)}`);
  }

  lines.push('');
  return lines.join('\n');
}

/**
 * Resolve a pinned `wrangler` JS entrypoint from local `node_modules` (crate root, optional search roots,
 * or explicit `WRANGLER_BIN`). Never spawns `npx` and never invokes a shell.
 */
export function resolveWranglerBin(searchRoot = CRATE_ROOT, { env = process.env } = {}) {
  const explicit = env?.WRANGLER_BIN?.trim();
  if (explicit) {
    const abs = resolve(explicit);
    if (!existsSync(abs)) {
      throw new Error(`WRANGLER_BIN entrypoint missing at ${abs}`);
    }
    return abs;
  }

  const roots = searchRoot === CRATE_ROOT
    ? [CRATE_ROOT, join(REPO_ROOT, 'crates', 'rightkit-relay-worker'), REPO_ROOT]
    : [searchRoot];

  for (const root of roots) {
    const pkgDir = join(root, 'node_modules', 'wrangler');
    const pkgPath = join(pkgDir, 'package.json');
    if (!existsSync(pkgPath)) continue;
    const pkg = JSON.parse(readFileSync(pkgPath, 'utf8'));
    const relBin = typeof pkg.bin === 'string' ? pkg.bin : pkg.bin?.wrangler;
    if (typeof relBin !== 'string' || relBin.trim() === '') {
      throw new Error(`wrangler package.json at ${pkgPath} declares no wrangler binary`);
    }
    const binPath = resolve(pkgDir, relBin);
    if (!existsSync(binPath)) {
      throw new Error(`wrangler entrypoint missing at ${binPath}`);
    }
    return binPath;
  }

  throw new Error(
    `pinned wrangler package not found under ${join(searchRoot, 'node_modules', 'wrangler')}; pass --wrangler-bin <path> or set WRANGLER_BIN`,
  );
}

/**
 * Execute the pinned wrangler JS entrypoint directly with `process.execPath` and `shell: false`.
 * Runs with an explicit isolated `cwd` (defaulting to the deployment state directory when supplied)
 * so ambient `wrangler.toml` files never interfere with `--config`.
 */
export function runWrangler(args, { cwd = CRATE_ROOT, input, capture = false, maxBuffer = DEFAULT_MAX_BUFFER, wranglerBin } = {}) {
  const bin = wranglerBin ?? resolveWranglerBin();
  const result = execFileSync(process.execPath, [bin, ...args], {
    cwd,
    input,
    encoding: 'utf8',
    maxBuffer,
    stdio: capture ? ['pipe', 'pipe', 'pipe'] : ['pipe', 'inherit', 'inherit'],
    shell: false,
  });
  return capture ? result : '';
}

function parseD1DatabaseId(output) {
  const match = /database_id\s*=\s*"([0-9a-f-]{36})"/i.exec(output) ?? /"uuid"\s*:\s*"([0-9a-f-]{36})"/i.exec(output);
  return match ? match[1] : null;
}

function parseDeployedUrl(output) {
  const match = /(https:\/\/[a-z0-9.-]+\.(?:workers\.dev|[a-z]{2,63}))/i.exec(output);
  return match ? match[1] : null;
}

function parseArgs(argv) {
  const command = argv[0];
  const flags = {};
  for (let i = 1; i < argv.length; i++) {
    const arg = argv[i];
    if (!arg.startsWith('--')) continue;
    const key = arg.slice(2);
    const next = argv[i + 1];
    if (next === undefined || next.startsWith('--')) {
      flags[key] = true;
    } else {
      flags[key] = next;
      i++;
    }
  }
  return { command, flags };
}

function ensureStateDir(stateDir) {
  mkdirSync(stateDir, { recursive: true, mode: 0o700 });
}

function readDeploymentState(stateDir) {
  const file = join(stateDir, 'deployment.json');
  if (!existsSync(file)) {
    throw new Error(`no deployment.json found in ${stateDir}; run deploy first`);
  }
  return JSON.parse(readFileSync(file, 'utf8'));
}

function writeDeploymentState(stateDir, state) {
  ensureStateDir(stateDir);
  writeFileSync(join(stateDir, 'deployment.json'), `${JSON.stringify(state, null, 2)}\n`, { mode: 0o600 });
}

export function buildDeployPlan(appConfig, flags) {
  const workerName = String(flags['worker-name'] ?? appConfig.defaults.workerName);
  const d1DatabaseName = String(flags['db-name'] ?? appConfig.defaults.d1DatabaseName);
  const r2BucketName = String(flags['bucket-name'] ?? appConfig.defaults.r2BucketName);
  for (const [label, val] of [
    ['workerName', workerName],
    ['d1DatabaseName', d1DatabaseName],
    ['r2BucketName', r2BucketName],
  ]) {
    if (!NAME_RE.test(val)) throw new Error(`invalid ${label} "${val}"`);
  }
  const origins = validateOrigins({
    domain: typeof flags.domain === 'string' ? flags.domain : undefined,
    apiOrigin: typeof flags['api-origin'] === 'string' ? flags['api-origin'] : undefined,
    vaultOrigin: typeof flags['vault-origin'] === 'string' ? flags['vault-origin'] : undefined,
    workersDev: Boolean(flags['workers-dev']),
    apiSubdomain: appConfig.defaults.apiSubdomain,
    vaultSubdomain: appConfig.defaults.vaultSubdomain,
  });
  const stateDir = resolve(typeof flags['state-dir'] === 'string' ? flags['state-dir'] : join(process.cwd(), '.sync-deploy', workerName));
  const mainPath = resolveBundleMainPath(flags);
  return { workerName, d1DatabaseName, r2BucketName, origins, stateDir, mainPath };
}

export async function cmdDeploy(appConfig, flags, deps = {}) {
  const execWrangler = deps.execWrangler ?? runWrangler;
  const wranglerBin = typeof flags['wrangler-bin'] === 'string' ? resolve(flags['wrangler-bin']) : deps.wranglerBin;
  const dryRun = Boolean(flags['dry-run']);
  const plan = buildDeployPlan(appConfig, flags);
  const stateFile = join(plan.stateDir, 'deployment.json');

  // Refuse re-deploying over an existing deployment state so SYNC_JWT_SECRET is never silently rotated.
  if (existsSync(stateFile)) {
    throw new Error(
      `deployment already exists in ${plan.stateDir} (deployment.json present); use \`upgrade\` to update an existing deployment without replacing SYNC_JWT_SECRET`,
    );
  }

  const configOutPath = join(plan.stateDir, 'wrangler.generated.toml');

  if (dryRun) {
    const toml = renderSingleOwnerWranglerToml({
      appConfig,
      workerName: plan.workerName,
      d1DatabaseName: plan.d1DatabaseName,
      d1DatabaseId: 'DRY_RUN_DATABASE_ID',
      r2BucketName: plan.r2BucketName,
      vaultOrigin: plan.origins.vaultOrigin,
      customApiHost: plan.origins.customApiHost,
      workersDev: plan.origins.workersDev,
      mainPath: plan.mainPath,
    });
    console.log(
      JSON.stringify(
        {
          dryRun: true,
          command: 'deploy',
          product: appConfig.productName,
          workerVersion: WORKER_VERSION,
          plan,
          steps: [
            `wrangler deployments list --name ${plan.workerName} --json`,
            `wrangler d1 create ${plan.d1DatabaseName}`,
            `wrangler r2 bucket create ${plan.r2BucketName}`,
            `write ${configOutPath}`,
            `wrangler d1 migrations apply DB_0 --remote --config ${configOutPath}`,
            `wrangler deploy --config ${configOutPath}`,
            `wrangler secret put SYNC_JWT_SECRET --config ${configOutPath}`,
            `wrangler secret put ENROLMENT_CLAIM_SECRET --config ${configOutPath}`,
          ],
          wranglerToml: toml,
        },
        null,
        2,
      ),
    );
    return;
  }

  if (!deps.skipBundleCheck && !existsSync(plan.mainPath)) {
    throw new Error(
      `packaged Rust Worker entrypoint not found at ${plan.mainPath}; run scripts/package-worker.mjs first or pass --bundle <dir>`,
    );
  }

  ensureStateDir(plan.stateDir);
  const wranglerOpts = (extra = {}) => ({ cwd: plan.stateDir, wranglerBin, ...extra });

  const providedDatabaseId = typeof flags['database-id'] === 'string' ? flags['database-id'].trim() : '';
  let databaseId = providedDatabaseId;
  if (!databaseId) {
    // Refuse before creating D1 or deploying if this Worker name already exists on Cloudflare
    // (or if Wrangler cannot clearly confirm it is absent), so an existing deployment's D1 binding
    // and SYNC_JWT_SECRET are never overwritten when running from a different directory.
    assertWorkerAbsent({ workerName: plan.workerName, cwd: plan.stateDir, wranglerBin, execWrangler });

    console.log(`Creating D1 database ${plan.d1DatabaseName}...`);
    const created = execWrangler(['d1', 'create', plan.d1DatabaseName], wranglerOpts({ capture: true }));
    databaseId = parseD1DatabaseId(created) ?? '';
    if (!databaseId) {
      throw new Error('could not parse D1 database_id from wrangler output; pass --database-id explicitly if it already exists');
    }
  }

  console.log(`Creating R2 bucket ${plan.r2BucketName}...`);
  try {
    execWrangler(['r2', 'bucket', 'create', plan.r2BucketName], wranglerOpts({ capture: true }));
  } catch (err) {
    const msg = String(err?.stderr ?? err?.message ?? '');
    if (!/already exists/i.test(msg)) throw err;
  }

  const toml = renderSingleOwnerWranglerToml({
    appConfig,
    workerName: plan.workerName,
    d1DatabaseName: plan.d1DatabaseName,
    d1DatabaseId: databaseId,
    r2BucketName: plan.r2BucketName,
    vaultOrigin: plan.origins.vaultOrigin,
    customApiHost: plan.origins.customApiHost,
    workersDev: plan.origins.workersDev,
    mainPath: plan.mainPath,
  });
  writeFileSync(configOutPath, toml, { mode: 0o600 });

  console.log('Applying D1 migrations to DB_0 (remote)...');
  execWrangler(['d1', 'migrations', 'apply', 'DB_0', '--remote', '--config', configOutPath], wranglerOpts());

  // When reusing an existing --database-id (for example after losing --state-dir), verify the database
  // is empty BEFORE deploying or uploading secrets so SYNC_JWT_SECRET is never overwritten on a live deployment.
  if (providedDatabaseId) {
    assertCloudflareTargetEmpty({ configOutPath, cwd: plan.stateDir, wranglerBin, execWrangler });
  }

  // Deploy the Worker script first so Cloudflare creates the script before `wrangler secret put`
  // attaches secrets (the Worker fails closed with 503 while SYNC_JWT_SECRET is unset).
  console.log(`Deploying ${plan.workerName}...`);
  const deployOut = execWrangler(['deploy', '--config', configOutPath], wranglerOpts({ capture: true }));
  const serviceUrl = plan.origins.apiOrigin ?? parseDeployedUrl(deployOut) ?? `https://${plan.workerName}.workers.dev`;

  const jwtSecret = randomBytes(32).toString('hex');
  const claimSecret = randomBytes(32).toString('hex');
  console.log('Uploading Worker secrets (SYNC_JWT_SECRET, ENROLMENT_CLAIM_SECRET)...');
  execWrangler(['secret', 'put', 'SYNC_JWT_SECRET', '--config', configOutPath], wranglerOpts({ input: `${jwtSecret}\n` }));
  execWrangler(['secret', 'put', 'ENROLMENT_CLAIM_SECRET', '--config', configOutPath], wranglerOpts({ input: `${claimSecret}\n` }));

  writeDeploymentState(plan.stateDir, {
    schema: 'rightkit-sync-deployment/1',
    productName: appConfig.productName,
    appId: appConfig.appId,
    workerName: plan.workerName,
    workerVersion: WORKER_VERSION,
    mainPath: plan.mainPath,
    d1DatabaseName: plan.d1DatabaseName,
    d1DatabaseId: databaseId,
    r2BucketName: plan.r2BucketName,
    apiOrigin: serviceUrl,
    vaultOrigin: plan.origins.vaultOrigin ?? null,
    customApiHost: plan.origins.customApiHost ?? null,
    workersDev: plan.origins.workersDev,
    deployedAt: new Date().toISOString(),
    history: [],
  });

  if (typeof flags['claim-file'] === 'string') {
    writeFileSync(resolve(flags['claim-file']), `${claimSecret}\n`, { mode: 0o600 });
  }

  console.log('');
  console.log(`${appConfig.productName} single-owner sync service deployed.`);
  console.log(`  Service URL:  ${serviceUrl}`);
  console.log(`  Health check: ${serviceUrl}/v2/sync/health`);
  if (plan.origins.vaultOrigin) {
    console.log(`  Web origin:   ${plan.origins.vaultOrigin} (CORS allowlisted)`);
  }
  console.log(`  State dir:    ${plan.stateDir}`);
  console.log('');
  console.log('One-time first-device enrolment claim secret (use once on your first device, then discard):');
  console.log(`  ${claimSecret}`);
}

export async function cmdUpgrade(appConfig, flags, deps = {}) {
  const execWrangler = deps.execWrangler ?? runWrangler;
  const wranglerBin = typeof flags['wrangler-bin'] === 'string' ? resolve(flags['wrangler-bin']) : deps.wranglerBin;
  const fetchImpl = deps.fetchImpl ?? fetch;
  const dryRun = Boolean(flags['dry-run']);
  const stateDir = resolve(String(flags['state-dir'] ?? ''));
  if (!flags['state-dir']) throw new Error('upgrade requires --state-dir <dir>');
  const state = dryRun && !existsSync(join(stateDir, 'deployment.json'))
    ? {
        workerName: appConfig.defaults.workerName,
        d1DatabaseName: appConfig.defaults.d1DatabaseName,
        d1DatabaseId: 'DRY_RUN_DATABASE_ID',
        r2BucketName: appConfig.defaults.r2BucketName,
        apiOrigin: `https://${appConfig.defaults.apiSubdomain}.example.com`,
        vaultOrigin: `https://${appConfig.defaults.vaultSubdomain}.example.com`,
        customApiHost: `${appConfig.defaults.apiSubdomain}.example.com`,
        workersDev: false,
        history: [],
      }
    : readDeploymentState(stateDir);

  const mainPath = (typeof flags.main === 'string' || typeof flags.bundle === 'string')
    ? resolveBundleMainPath(flags)
    : (typeof state.mainPath === 'string' ? state.mainPath : DEFAULT_BUNDLE_ENTRY);
  const configOutPath = join(stateDir, 'wrangler.generated.toml');
  const toml = renderSingleOwnerWranglerToml({
    appConfig,
    workerName: state.workerName,
    d1DatabaseName: state.d1DatabaseName,
    d1DatabaseId: state.d1DatabaseId,
    r2BucketName: state.r2BucketName,
    vaultOrigin: state.vaultOrigin ?? undefined,
    customApiHost: state.customApiHost ?? undefined,
    workersDev: Boolean(state.workersDev),
    mainPath,
  });

  if (dryRun) {
    console.log(
      JSON.stringify(
        {
          dryRun: true,
          command: 'upgrade',
          workerVersion: WORKER_VERSION,
          steps: [
            `wrangler deployments list --json --config ${configOutPath}`,
            `write ${configOutPath}`,
            `wrangler d1 migrations apply DB_0 --remote --config ${configOutPath}`,
            `wrangler deploy --config ${configOutPath}`,
            `GET ${state.apiOrigin}/v2/sync/health`,
          ],
          wranglerToml: toml,
        },
        null,
        2,
      ),
    );
    return;
  }

  if (!deps.skipBundleCheck && !existsSync(mainPath)) {
    throw new Error(
      `packaged Rust Worker entrypoint not found at ${mainPath}; run scripts/package-worker.mjs first or pass --bundle <dir>`,
    );
  }

  const wranglerOpts = (extra = {}) => ({ cwd: stateDir, wranglerBin, ...extra });

  let previousVersionId = null;
  try {
    const listRaw = execWrangler(['deployments', 'list', '--json', '--config', configOutPath], wranglerOpts({ capture: true }));
    const list = JSON.parse(listRaw);
    const latest = Array.isArray(list) ? list[list.length - 1] : null;
    previousVersionId = latest?.id ?? latest?.versions?.[0]?.version_id ?? null;
  } catch {
    previousVersionId = null;
  }

  writeFileSync(configOutPath, toml, { mode: 0o600 });
  console.log('Applying additive D1 migrations before code deploy...');
  execWrangler(['d1', 'migrations', 'apply', 'DB_0', '--remote', '--config', configOutPath], wranglerOpts());
  console.log(`Deploying updated ${state.workerName} (${WORKER_VERSION})...`);
  execWrangler(['deploy', '--config', configOutPath], wranglerOpts());

  const healthRes = await fetchImpl(`${state.apiOrigin}/v2/sync/health`);
  if (!healthRes.ok) {
    throw new Error(`post-upgrade health check failed with HTTP ${healthRes.status}; run rollback`);
  }

  const history = Array.isArray(state.history) ? state.history : [];
  history.push({
    previousWorkerVersion: state.workerVersion ?? 'unknown',
    previousDeploymentId: previousVersionId,
    upgradedAt: new Date().toISOString(),
  });
  writeDeploymentState(stateDir, {
    ...state,
    workerVersion: WORKER_VERSION,
    mainPath,
    deployedAt: new Date().toISOString(),
    history,
  });
  console.log(`Upgrade complete: ${state.apiOrigin} is healthy (${WORKER_VERSION}).`);
}

export async function cmdRollback(_appConfig, flags, deps = {}) {
  const execWrangler = deps.execWrangler ?? runWrangler;
  const wranglerBin = typeof flags['wrangler-bin'] === 'string' ? resolve(flags['wrangler-bin']) : deps.wranglerBin;
  const fetchImpl = deps.fetchImpl ?? fetch;
  const dryRun = Boolean(flags['dry-run']);
  const stateDir = resolve(String(flags['state-dir'] ?? ''));
  if (!flags['state-dir']) throw new Error('rollback requires --state-dir <dir>');
  const configOutPath = join(stateDir, 'wrangler.generated.toml');
  const versionId = typeof flags['version-id'] === 'string' ? flags['version-id'].trim() : undefined;

  const args = ['rollback'];
  if (versionId) args.push(versionId);
  args.push('--config', configOutPath, '--yes');

  if (dryRun) {
    console.log(
      JSON.stringify(
        {
          dryRun: true,
          command: 'rollback',
          steps: [`wrangler ${args.join(' ')}`, 'Additive D1 migrations remain in place safely without data loss'],
        },
        null,
        2,
      ),
    );
    return;
  }

  const state = readDeploymentState(stateDir);
  console.log(`Rolling back ${state.workerName} (D1 schema and data stay intact)...`);
  execWrangler(args, { cwd: stateDir, wranglerBin });
  const healthRes = await fetchImpl(`${state.apiOrigin}/v2/sync/health`);
  if (!healthRes.ok) {
    throw new Error(`post-rollback health check failed with HTTP ${healthRes.status}`);
  }
  console.log(`Rollback complete: ${state.apiOrigin} is healthy.`);
}

/**
 * Strictly validate a `wrangler d1 execute --json` response and return its `results` array.
 * Fails closed on non-JSON, empty/malformed envelopes, `success: false`, or missing `results`.
 */
export function parseD1Results(raw, context) {
  let parsed;
  try {
    parsed = JSON.parse(raw);
  } catch {
    throw new Error(`unexpected non-JSON D1 response during ${context}`);
  }
  if (!Array.isArray(parsed) || parsed.length < 1 || !parsed[0] || typeof parsed[0] !== 'object') {
    throw new Error(`unexpected D1 response shape during ${context}`);
  }
  if (parsed[0].success === false) {
    throw new Error(`D1 query failed during ${context}`);
  }
  if (!Array.isArray(parsed[0].results)) {
    throw new Error(`D1 response missing results array during ${context}`);
  }
  return parsed[0].results;
}

function compareRowsByKeys(keys) {
  return (a, b) => {
    for (const k of keys) {
      const av = a[k];
      const bv = b[k];
      if (av === bv) continue;
      if (typeof av === 'number' && typeof bv === 'number') return av - bv;
      const as = String(av ?? '');
      const bs = String(bv ?? '');
      if (as < bs) return -1;
      if (as > bs) return 1;
    }
    return 0;
  };
}

/**
 * Page every durable table out of Cloudflare D1 using monotonic `rowid` keyset pagination (avoiding OFFSET
 * skipping) with bounded per-page stdout captures, then verify the exported row count matches `SELECT COUNT(*)`.
 */
export function exportCloudflareTables({ configOutPath, cwd, wranglerBin, pageSize, execWrangler = runWrangler }) {
  const execOpts = { cwd: cwd ?? dirname(configOutPath), wranglerBin, capture: true, maxBuffer: DEFAULT_MAX_BUFFER };
  const tables = {};
  for (const spec of BACKUP_TABLE_SPECS) {
    const limit = Number.isSafeInteger(pageSize) && pageSize > 0 ? pageSize : spec.pageSize;
    const rows = [];
    let lastRowid = 0;
    for (;;) {
      const sql = `SELECT rowid AS __rk_export_rowid, * FROM ${spec.name} WHERE rowid > ${lastRowid} ORDER BY rowid ASC LIMIT ${limit};`;
      const raw = execWrangler(
        ['d1', 'execute', 'DB_0', '--remote', '--json', '--config', configOutPath, '--command', sql],
        execOpts,
      );
      const page = parseD1Results(raw, `export ${spec.name}`);
      for (const row of page) {
        const rid = Number(row?.__rk_export_rowid);
        if (!Number.isSafeInteger(rid) || rid <= lastRowid) {
          throw new Error(`non-monotonic rowid during export of ${spec.name}`);
        }
        lastRowid = rid;
        const clean = { ...row };
        delete clean.__rk_export_rowid;
        rows.push(clean);
      }
      if (page.length < limit) break;
    }
    // Verify exported row count matches the table count so concurrent mutations never produce a silently partial backup.
    const countRaw = execWrangler(
      ['d1', 'execute', 'DB_0', '--remote', '--json', '--config', configOutPath, '--command', `SELECT COUNT(*) AS n FROM ${spec.name};`],
      execOpts,
    );
    const countResults = parseD1Results(countRaw, `count ${spec.name}`);
    const expectedCount = Number(countResults[0]?.n);
    if (!Number.isSafeInteger(expectedCount) || expectedCount < 0) {
      throw new Error(`unexpected COUNT(*) result for ${spec.name}`);
    }
    if (expectedCount !== rows.length) {
      throw new Error(`export count mismatch for ${spec.name}: exported ${rows.length} rows but table reports ${expectedCount}; retry backup`);
    }
    rows.sort(compareRowsByKeys(spec.sortKeys));
    tables[spec.name] = rows;
  }
  return tables;
}

const WORKER_NOT_FOUND_RE = /\b10007\b|workers\.api\.error\.script_not_found|\bscript_not_found\b/i;

/**
 * Ask Cloudflare whether `workerName` already exists BEFORE creating D1/R2 or deploying.
 * Refuses if the worker exists OR if Wrangler's answer is unclear (fail closed), naming
 * `upgrade` and `--database-id` so an existing deployment's D1 binding and secrets are never overwritten.
 */
export function assertWorkerAbsent({ workerName, cwd, wranglerBin, execWrangler = runWrangler }) {
  try {
    execWrangler(['deployments', 'list', '--name', workerName, '--json'], {
      cwd,
      wranglerBin,
      capture: true,
    });
  } catch (err) {
    const detail = [err?.stderr, err?.stdout, err?.message]
      .filter((v) => typeof v === 'string' && v.trim() !== '')
      .join(' ');
    if (WORKER_NOT_FOUND_RE.test(detail)) {
      return;
    }
    throw new Error(
      `could not verify whether worker "${workerName}" already exists on Cloudflare (${detail || 'unknown error'}); refusing fresh deploy — use \`upgrade\` with the original --state-dir, or pass --database-id <id> to finish an interrupted deploy against an empty database`,
    );
  }
  throw new Error(
    `worker "${workerName}" already exists on Cloudflare; refusing fresh deploy so SYNC_JWT_SECRET and D1 bindings are not overwritten — use \`upgrade\` with the original --state-dir, or pass --database-id <id> to finish an interrupted deploy against an empty database`,
  );
}

/**
 * Query every durable/session state table in Cloudflare D1 in chunks of <= 4 `UNION ALL` clauses
 * (staying under Cloudflare D1's compound-SELECT limit, code 7500) and refuse if ANY table holds rows.
 * Excludes ephemeral throttle/rate-limit tables so stray requests to a fresh deployment do not block restore.
 */
export function assertCloudflareTargetEmpty({ configOutPath, cwd, wranglerBin, execWrangler = runWrangler }) {
  const counts = new Map();
  for (let i = 0; i < ALL_STATE_TABLES.length; i += D1_EMPTINESS_CHUNK_SIZE) {
    const chunk = ALL_STATE_TABLES.slice(i, i + D1_EMPTINESS_CHUNK_SIZE);
    const sql = `${chunk.map((t) => `SELECT '${t}' AS tbl, COUNT(*) AS n FROM ${t}`).join(' UNION ALL ')};`;
    const raw = execWrangler(
      ['d1', 'execute', 'DB_0', '--remote', '--json', '--config', configOutPath, '--command', sql],
      { cwd: cwd ?? dirname(configOutPath), wranglerBin, capture: true },
    );
    const rows = parseD1Results(raw, 'target emptiness check');
    for (const row of rows) {
      if (typeof row?.tbl === 'string') counts.set(row.tbl, Number(row.n));
    }
  }
  for (const table of ALL_STATE_TABLES) {
    if (!counts.has(table) || !Number.isSafeInteger(counts.get(table))) {
      throw new Error(`could not verify emptiness of target Cloudflare D1 table ${table}; refusing operation`);
    }
  }
  const nonEmpty = ALL_STATE_TABLES.filter((table) => counts.get(table) > 0).map((table) => `${table}=${counts.get(table)}`);
  if (nonEmpty.length > 0) {
    throw new Error(
      `target Cloudflare D1 database is not empty (${nonEmpty.join(', ')}); cannot overwrite or rerun into a populated or half-restored target — use a new empty database`,
    );
  }
}

export async function cmdBackup(_appConfig, flags, deps = {}) {
  const execWrangler = deps.execWrangler ?? runWrangler;
  const wranglerBin = typeof flags['wrangler-bin'] === 'string' ? resolve(flags['wrangler-bin']) : deps.wranglerBin;
  const env = deps.env ?? process.env;
  const fetchImpl = deps.fetchImpl ?? fetch;
  const dryRun = Boolean(flags['dry-run']);
  const mode = String(flags.mode ?? 'cloudflare');
  if (mode !== 'cloudflare') {
    throw new Error(`unsupported backup mode "${mode}"; cf-deploy handles Cloudflare D1+R2 deployments only`);
  }
  const outDir = flags.out ? resolve(String(flags.out)) : '';
  if (!outDir) throw new Error('backup requires --out <backup-dir>');

  const stateDir = flags['state-dir'] ? resolve(String(flags['state-dir'])) : '';
  if (!stateDir) throw new Error('backup requires --state-dir <dir>');
  const configOutPath = join(stateDir, 'wrangler.generated.toml');

  if (dryRun) {
    console.log(
      JSON.stringify(
        {
          dryRun: true,
          command: 'backup',
          mode: 'cloudflare',
          outDir,
          tables: BACKUP_TABLE_SPECS.map((t) => t.name),
          steps: [
            'require CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID for complete R2 object enumeration',
            `page each durable table from DB_0 via wrangler d1 execute --remote --json --config ${configOutPath}`,
            'list and download all sealed R2 blobs via wrangler r2 object get',
            `write SHA-256 verified rightkit-sync-backup/1 archive to ${outDir}`,
          ],
        },
        null,
        2,
      ),
    );
    return;
  }

  // Fail closed when R2 listing credentials are absent so cloud backup never reports success with missing /v2/files blobs.
  const cfToken = env.CLOUDFLARE_API_TOKEN?.trim();
  const cfAccount = env.CLOUDFLARE_ACCOUNT_ID?.trim();
  if (!cfToken || !cfAccount) {
    throw new Error(
      'cloudflare backup requires CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID to enumerate and export R2 attachments; refusing partial backup',
    );
  }

  const state = readDeploymentState(stateDir);
  const tables = exportCloudflareTables({
    configOutPath,
    cwd: stateDir,
    wranglerBin,
    pageSize: deps.pageSize,
    execWrangler,
  });

  // Collect referenced R2 keys: v1 spilled records + complete R2 bucket listing (including /v2/files sealed attachments).
  const blobKeys = new Set();
  for (const row of tables.records ?? []) {
    if (typeof row.r2_key === 'string' && row.r2_key) blobKeys.add(row.r2_key);
  }

  let cursor = '';
  for (;;) {
    const qs = cursor ? `?cursor=${encodeURIComponent(cursor)}` : '';
    const res = await fetchImpl(
      `https://api.cloudflare.com/client/v4/accounts/${encodeURIComponent(cfAccount)}/r2/buckets/${encodeURIComponent(state.r2BucketName)}/objects${qs}`,
      { headers: { authorization: `Bearer ${cfToken}` } },
    );
    if (!res.ok) {
      throw new Error(`failed to list R2 objects for backup (HTTP ${res.status})`);
    }
    const payload = await res.json();
    if (!payload || typeof payload !== 'object' || payload.success === false) {
      throw new Error('R2 object listing reported failure; refusing partial backup');
    }
    const objects = Array.isArray(payload.result) ? payload.result : payload.result?.objects;
    if (!Array.isArray(objects)) {
      throw new Error('unexpected R2 object listing response shape; refusing partial backup');
    }
    for (const obj of objects) {
      if (typeof obj?.key === 'string' && obj.key) blobKeys.add(obj.key);
    }
    const isTruncated = Boolean(payload.result_info?.is_truncated);
    const nextCursor = typeof payload.result_info?.cursor === 'string' ? payload.result_info.cursor.trim() : '';
    if (isTruncated) {
      if (!nextCursor) {
        throw new Error('R2 object listing was truncated without a continuation cursor; refusing partial backup');
      }
      if (nextCursor === cursor) {
        throw new Error('R2 object listing returned a repeated continuation cursor; refusing partial backup');
      }
      cursor = nextCursor;
      continue;
    }
    break;
  }

  const blobs = [];
  const tmpBlobDir = join(outDir, '.tmp-blobs');
  mkdirSync(tmpBlobDir, { recursive: true, mode: 0o700 });
  try {
    for (const key of blobKeys) {
      const tmpFile = join(tmpBlobDir, 'object.bin');
      execWrangler(['r2', 'object', 'get', `${state.r2BucketName}/${key}`, '--remote', '--file', tmpFile], {
        cwd: stateDir,
        wranglerBin,
        capture: true,
      });
      blobs.push({ key, bytes: new Uint8Array(readFileSync(tmpFile)) });
    }
  } finally {
    rmSync(tmpBlobDir, { recursive: true, force: true });
  }

  const manifest = await writeBackupArchive({
    outDir,
    tables,
    blobs,
    deploymentMode: 'single-owner',
    workerVersion: WORKER_VERSION,
  });
  console.log(JSON.stringify({ backedUp: true, outDir, format: manifest.format, tables: manifest.tables, blobs: manifest.blobs.length }, null, 2));
}

export async function cmdRestore(_appConfig, flags, deps = {}) {
  const execWrangler = deps.execWrangler ?? runWrangler;
  const wranglerBin = typeof flags['wrangler-bin'] === 'string' ? resolve(flags['wrangler-bin']) : deps.wranglerBin;
  const dryRun = Boolean(flags['dry-run']);
  const mode = String(flags.mode ?? 'cloudflare');
  if (mode !== 'cloudflare') {
    throw new Error(`unsupported restore mode "${mode}"; cf-deploy handles Cloudflare D1+R2 deployments only`);
  }
  const backupDir = flags.in ? resolve(String(flags.in)) : '';
  if (!backupDir) throw new Error('restore requires --in <backup-dir>');

  const stateDir = flags['state-dir'] ? resolve(String(flags['state-dir'])) : '';
  if (!stateDir) throw new Error('restore requires --state-dir <dir>');
  const configOutPath = join(stateDir, 'wrangler.generated.toml');

  if (dryRun) {
    console.log(
      JSON.stringify(
        {
          dryRun: true,
          command: 'restore',
          mode: 'cloudflare',
          backupDir,
          steps: [
            `verify manifest, SHA-256 checksums, v2_log hash chain, and checkpoint floors in ${backupDir}`,
            `verify all ${ALL_STATE_TABLES.length} tables in target DB_0 are empty`,
            `wrangler d1 execute DB_0 --remote --file <generated-restore.sql> --config ${configOutPath}`,
            'upload each verified entry.file via wrangler r2 object put',
          ],
        },
        null,
        2,
      ),
    );
    return;
  }

  const state = readDeploymentState(stateDir);
  const verified = await verifyBackup(backupDir);
  const { sql } = await generateRestoreSql(backupDir);

  // Refuse non-empty target deployment across EVERY state table before writing anything.
  assertCloudflareTargetEmpty({ configOutPath, cwd: stateDir, wranglerBin, execWrangler });

  const sqlPath = join(stateDir, 'restore.generated.sql');
  writeFileSync(sqlPath, sql, { mode: 0o600 });
  try {
    execWrangler(['d1', 'execute', 'DB_0', '--remote', '--file', sqlPath, '--config', configOutPath], {
      cwd: stateDir,
      wranglerBin,
    });

    const backupRoot = resolve(backupDir);
    for (const blob of verified.blobs) {
      // Upload the exact verified entry.file path from the manifest (never reconstructed from sha256).
      const file = resolve(backupRoot, blob.file);
      if (!file.startsWith(`${backupRoot}${sep}`)) {
        throw new Error(`refusing blob path outside backup directory: ${blob.file}`);
      }
      execWrangler(['r2', 'object', 'put', `${state.r2BucketName}/${blob.key}`, '--remote', '--file', file], {
        cwd: stateDir,
        wranglerBin,
      });
    }
  } catch (err) {
    const detail = err instanceof Error ? err.message : String(err);
    throw new Error(
      `restore failed partway through and may have left partial state in the target deployment; retrying against the same target will be refused — use a new empty database (${detail})`,
    );
  }
  console.log(JSON.stringify({ restored: true, workerName: state.workerName, blobs: verified.blobs.length }, null, 2));
}

async function main() {
  const { command, flags } = parseArgs(process.argv.slice(2));
  if (!command || command === '--help' || command === '-h') {
    console.log('Usage: node scripts/cf-deploy.mjs <deploy|upgrade|rollback|backup|restore> --config <app-config.json> [options]');
    process.exit(0);
  }
  if (typeof flags.config !== 'string') {
    throw new Error('--config <path-to-app-config.json> is required');
  }
  const appConfig = loadAppConfig(resolve(flags.config));
  switch (command) {
    case 'deploy':
      await cmdDeploy(appConfig, flags);
      break;
    case 'upgrade':
      await cmdUpgrade(appConfig, flags);
      break;
    case 'rollback':
      await cmdRollback(appConfig, flags);
      break;
    case 'backup':
      await cmdBackup(appConfig, flags);
      break;
    case 'restore':
      await cmdRestore(appConfig, flags);
      break;
    default:
      throw new Error(`unknown command "${command}" (expected deploy, upgrade, rollback, backup, or restore)`);
  }
}

const isEntrypoint = process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isEntrypoint) {
  main().catch((err) => {
    console.error(`cf-deploy error: ${err instanceof Error ? err.message : String(err)}`);
    process.exit(1);
  });
}
