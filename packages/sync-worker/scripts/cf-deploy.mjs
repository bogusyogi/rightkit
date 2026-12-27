#!/usr/bin/env node
/**
 * One-command Cloudflare single-owner deployment, upgrade, rollback, and ciphertext backup/restore CLI
 * for `@rightkit/sync-worker`, parameterized by an app config file (e.g. Ward's `deploy/cloudflare/ward-cloudflare.json`).
 *
 * All Worker and deployment logic lives here in RightKit; consuming apps pass naming and defaults only.
 *
 * Commands:
 *   deploy    --config <app.json> [--domain <example.com> | --api-origin <url> --vault-origin <url> | --workers-dev]
 *             [--state-dir <dir>] [--worker-name <name>] [--db-name <name>] [--bucket-name <name>]
 *             [--claim-file <path>] [--dry-run]
 *   upgrade   --config <app.json> --state-dir <dir> [--dry-run]
 *   rollback  --config <app.json> --state-dir <dir> [--version-id <id>] [--dry-run]
 *   backup    --config <app.json> --out <backup-dir> [--mode cloudflare --state-dir <dir> | --mode selfhost --data-dir <dir>] [--dry-run]
 *   restore   --config <app.json> --in <backup-dir> [--mode cloudflare --state-dir <dir> | --mode selfhost --data-dir <dir>] [--dry-run]
 */

import { execFileSync } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve, sep } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const PACKAGE_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const MIGRATIONS_DIR = join(PACKAGE_ROOT, 'migrations');
const ENTRYPOINT_PATH = join(PACKAGE_ROOT, 'src', 'index.ts');
const PACKAGE_JSON = JSON.parse(readFileSync(join(PACKAGE_ROOT, 'package.json'), 'utf8'));

const NAME_RE = /^[a-z0-9][a-z0-9-]{1,62}$/;
const APP_ID_RE = /^[a-z0-9][a-z0-9._-]{0,63}$/;
const DOMAIN_RE = /^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$/;
const SUBDOMAIN_RE = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/;
const LOOPBACK_HOSTS = new Set(['localhost', '127.0.0.1', '[::1]']);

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

// Durable/session state tables checked for emptiness before restore or --database-id deploy.
// Intentionally excludes v2_throttle and rate_limits because unauthenticated requests to a fresh
// deployment write throttle rows and must never block a legitimate restore.
export const ALL_STATE_TABLES = [
  'v2_deployment_owner',
  'v2_roster',
  'v2_devices',
  'v2_log',
  'v2_recovery',
  'v2_pair_slots',
  'v2_pair_messages',
  'v2_recovery_tokens',
  'zones',
  'records',
  'erased_accounts',
];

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
      tombstoneCompactDays: Number.isSafeInteger(d.tombstoneCompactDays) ? d.tombstoneCompactDays : 90,
      blobSpillBytes: Number.isSafeInteger(d.blobSpillBytes) ? d.blobSpillBytes : 65_536,
    },
  };
}

function tomlString(v) {
  return JSON.stringify(String(v));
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
  mainPath = ENTRYPOINT_PATH,
  migrationsDir = MIGRATIONS_DIR,
}) {
  const lines = [
    '# Generated by @rightkit/sync-worker scripts/cf-deploy.mjs (single-owner profile).',
    '# Secrets (SYNC_JWT_SECRET, ENROLMENT_CLAIM_SECRET) are uploaded via `wrangler secret put` and never written here.',
    `name = ${tomlString(workerName)}`,
    `main = ${tomlString(mainPath)}`,
    'compatibility_date = "2025-09-01"',
    `workers_dev = ${workersDev ? 'true' : 'false'}`,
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
    'SHARD_COUNT = "1"',
    `CF_PLAN = ${tomlString(appConfig.defaults.cfPlan)}`,
    `MAX_SAVE_RECORDS = ${tomlString(appConfig.defaults.maxSaveRecords)}`,
    `ALLOWED_APPS = ${tomlString(appConfig.allowedApps.join(','))}`,
    `RECOVERY_APP = ${tomlString(appConfig.recoveryApp)}`,
    `RATE_LIMIT_PER_MINUTE = ${tomlString(appConfig.defaults.rateLimitPerMinute)}`,
    `ACCOUNT_STORAGE_CAP_BYTES = ${tomlString(appConfig.defaults.accountStorageCapBytes)}`,
    `FILE_STORAGE_CAP_BYTES = ${tomlString(appConfig.defaults.fileStorageCapBytes)}`,
    `TOMBSTONE_COMPACT_DAYS = ${tomlString(appConfig.defaults.tombstoneCompactDays)}`,
    `BLOB_SPILL_BYTES = ${tomlString(appConfig.defaults.blobSpillBytes)}`,
  );

  if (vaultOrigin) {
    lines.push(`WEB_ORIGINS = ${tomlString(vaultOrigin)}`);
  }

  lines.push('');
  return lines.join('\n');
}

/**
 * Resolve the pinned `wrangler` JS entrypoint directly from `packages/sync-worker/node_modules`.
 * Never spawns `npx` and never invokes a shell.
 */
export function resolveWranglerBin(packageRoot = PACKAGE_ROOT) {
  const pkgDir = join(packageRoot, 'node_modules', 'wrangler');
  const pkgPath = join(pkgDir, 'package.json');
  if (!existsSync(pkgPath)) {
    throw new Error(`pinned wrangler package not found in ${pkgDir}; run \`pnpm install\` in packages/sync-worker first`);
  }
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

/**
 * Execute the pinned wrangler JS entrypoint directly with `process.execPath` and `shell: false`.
 * Arguments are passed strictly as an argv array so SQL, paths with spaces, and blob keys are never shell-interpreted.
 */
export function runWrangler(args, { input, capture = false, maxBuffer = DEFAULT_MAX_BUFFER, wranglerBin } = {}) {
  const bin = wranglerBin ?? resolveWranglerBin();
  const result = execFileSync(process.execPath, [bin, ...args], {
    cwd: PACKAGE_ROOT,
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
  return { workerName, d1DatabaseName, r2BucketName, origins, stateDir };
}

export async function cmdDeploy(appConfig, flags, deps = {}) {
  const execWrangler = deps.execWrangler ?? runWrangler;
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
    });
    console.log(
      JSON.stringify(
        {
          dryRun: true,
          command: 'deploy',
          product: appConfig.productName,
          workerVersion: PACKAGE_JSON.version,
          plan,
          steps: [
            `wrangler d1 create ${plan.d1DatabaseName}`,
            `wrangler r2 bucket create ${plan.r2BucketName}`,
            `write ${configOutPath}`,
            `wrangler d1 migrations apply DB_0 --remote --config ${configOutPath}`,
            `wrangler secret put SYNC_JWT_SECRET --config ${configOutPath}`,
            `wrangler secret put ENROLMENT_CLAIM_SECRET --config ${configOutPath}`,
            `wrangler deploy --config ${configOutPath}`,
          ],
          wranglerToml: toml,
        },
        null,
        2,
      ),
    );
    return;
  }

  ensureStateDir(plan.stateDir);

  const providedDatabaseId = typeof flags['database-id'] === 'string' ? flags['database-id'].trim() : '';
  let databaseId = providedDatabaseId;
  if (!databaseId) {
    console.log(`Creating D1 database ${plan.d1DatabaseName}...`);
    const created = execWrangler(['d1', 'create', plan.d1DatabaseName], { capture: true });
    databaseId = parseD1DatabaseId(created) ?? '';
    if (!databaseId) {
      throw new Error('could not parse D1 database_id from wrangler output; pass --database-id explicitly if it already exists');
    }
  }

  console.log(`Creating R2 bucket ${plan.r2BucketName}...`);
  try {
    execWrangler(['r2', 'bucket', 'create', plan.r2BucketName], { capture: true });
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
  });
  writeFileSync(configOutPath, toml, { mode: 0o600 });

  console.log('Applying D1 migrations to DB_0 (remote)...');
  execWrangler(['d1', 'migrations', 'apply', 'DB_0', '--remote', '--config', configOutPath]);

  // When reusing an existing --database-id (for example after losing --state-dir), verify the database
  // is empty BEFORE uploading secrets so SYNC_JWT_SECRET is never overwritten on a live/claimed deployment.
  if (providedDatabaseId) {
    assertCloudflareTargetEmpty({ configOutPath, execWrangler });
  }

  const jwtSecret = randomBytes(32).toString('hex');
  const claimSecret = randomBytes(32).toString('hex');
  console.log('Uploading Worker secrets (SYNC_JWT_SECRET, ENROLMENT_CLAIM_SECRET)...');
  execWrangler(['secret', 'put', 'SYNC_JWT_SECRET', '--config', configOutPath], { input: `${jwtSecret}\n` });
  execWrangler(['secret', 'put', 'ENROLMENT_CLAIM_SECRET', '--config', configOutPath], { input: `${claimSecret}\n` });

  console.log(`Deploying ${plan.workerName}...`);
  const deployOut = execWrangler(['deploy', '--config', configOutPath], { capture: true });
  const serviceUrl = plan.origins.apiOrigin ?? parseDeployedUrl(deployOut) ?? `https://${plan.workerName}.workers.dev`;

  writeDeploymentState(plan.stateDir, {
    schema: 'rightkit-sync-deployment/1',
    productName: appConfig.productName,
    appId: appConfig.appId,
    workerName: plan.workerName,
    workerVersion: PACKAGE_JSON.version,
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
  });

  if (dryRun) {
    console.log(
      JSON.stringify(
        {
          dryRun: true,
          command: 'upgrade',
          workerVersion: PACKAGE_JSON.version,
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

  let previousVersionId = null;
  try {
    const listRaw = execWrangler(['deployments', 'list', '--json', '--config', configOutPath], { capture: true });
    const list = JSON.parse(listRaw);
    const latest = Array.isArray(list) ? list[list.length - 1] : null;
    previousVersionId = latest?.id ?? latest?.versions?.[0]?.version_id ?? null;
  } catch {
    previousVersionId = null;
  }

  writeFileSync(configOutPath, toml, { mode: 0o600 });
  console.log('Applying additive D1 migrations before code deploy...');
  execWrangler(['d1', 'migrations', 'apply', 'DB_0', '--remote', '--config', configOutPath]);
  console.log(`Deploying updated ${state.workerName} (${PACKAGE_JSON.version})...`);
  execWrangler(['deploy', '--config', configOutPath]);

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
    workerVersion: PACKAGE_JSON.version,
    deployedAt: new Date().toISOString(),
    history,
  });
  console.log(`Upgrade complete: ${state.apiOrigin} is healthy (${PACKAGE_JSON.version}).`);
}

export async function cmdRollback(_appConfig, flags, deps = {}) {
  const execWrangler = deps.execWrangler ?? runWrangler;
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
  execWrangler(args);
  const healthRes = await fetchImpl(`${state.apiOrigin}/v2/sync/health`);
  if (!healthRes.ok) {
    throw new Error(`post-rollback health check failed with HTTP ${healthRes.status}`);
  }
  console.log(`Rollback complete: ${state.apiOrigin} is healthy.`);
}

async function loadBackupModule() {
  const distPath = join(PACKAGE_ROOT, 'dist', 'selfhost', 'backup.js');
  if (!existsSync(distPath)) {
    throw new Error('selfhost backup module is not built yet; run `pnpm build:selfhost` inside packages/sync-worker first');
  }
  return import(pathToFileURL(distPath).href);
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
export function exportCloudflareTables({ configOutPath, pageSize, execWrangler = runWrangler }) {
  const tables = {};
  for (const spec of BACKUP_TABLE_SPECS) {
    const limit = Number.isSafeInteger(pageSize) && pageSize > 0 ? pageSize : spec.pageSize;
    const rows = [];
    let lastRowid = 0;
    for (;;) {
      const sql = `SELECT rowid AS __rk_export_rowid, * FROM ${spec.name} WHERE rowid > ${lastRowid} ORDER BY rowid ASC LIMIT ${limit};`;
      const raw = execWrangler(
        ['d1', 'execute', 'DB_0', '--remote', '--json', '--config', configOutPath, '--command', sql],
        { capture: true, maxBuffer: DEFAULT_MAX_BUFFER },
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
      { capture: true },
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

/**
 * Query every durable/session state table in Cloudflare D1 and refuse if ANY table holds rows.
 * Excludes ephemeral throttle/rate-limit tables so stray requests to a fresh deployment do not block restore.
 */
export function assertCloudflareTargetEmpty({ configOutPath, execWrangler = runWrangler }) {
  const sql = `${ALL_STATE_TABLES.map((t) => `SELECT '${t}' AS tbl, COUNT(*) AS n FROM ${t}`).join(' UNION ALL ')};`;
  const raw = execWrangler(
    ['d1', 'execute', 'DB_0', '--remote', '--json', '--config', configOutPath, '--command', sql],
    { capture: true },
  );
  const rows = parseD1Results(raw, 'target emptiness check');
  const counts = new Map();
  for (const row of rows) {
    if (typeof row?.tbl === 'string') counts.set(row.tbl, Number(row.n));
  }
  for (const table of ALL_STATE_TABLES) {
    if (!counts.has(table) || !Number.isSafeInteger(counts.get(table))) {
      throw new Error(`could not verify emptiness of target Cloudflare D1 table ${table}; refusing operation`);
    }
  }
  const nonEmpty = ALL_STATE_TABLES.filter((table) => counts.get(table) > 0).map((table) => `${table}=${counts.get(table)}`);
  if (nonEmpty.length > 0) {
    throw new Error(`target Cloudflare D1 database is not empty (${nonEmpty.join(', ')}); requires a fresh deployment`);
  }
}

export async function cmdBackup(_appConfig, flags, deps = {}) {
  const execWrangler = deps.execWrangler ?? runWrangler;
  const env = deps.env ?? process.env;
  const fetchImpl = deps.fetchImpl ?? fetch;
  const dryRun = Boolean(flags['dry-run']);
  const mode = String(flags.mode ?? 'cloudflare');
  const outDir = flags.out ? resolve(String(flags.out)) : '';
  if (!outDir) throw new Error('backup requires --out <backup-dir>');

  if (mode === 'selfhost') {
    const dataDir = flags['data-dir'] ? resolve(String(flags['data-dir'])) : '';
    if (!dataDir) throw new Error('backup --mode selfhost requires --data-dir <dir>');
    if (dryRun) {
      console.log(JSON.stringify({ dryRun: true, command: 'backup', mode, dataDir, outDir }, null, 2));
      return;
    }
    const { exportSelfhostBackup } = await loadBackupModule();
    const manifest = await exportSelfhostBackup({
      dataDir,
      outDir,
      deploymentMode: 'single-owner',
      workerVersion: PACKAGE_JSON.version,
    });
    console.log(JSON.stringify({ backedUp: true, outDir, format: manifest.format, tables: manifest.tables, blobs: manifest.blobs.length }, null, 2));
    return;
  }

  const stateDir = flags['state-dir'] ? resolve(String(flags['state-dir'])) : '';
  if (!stateDir) throw new Error('backup --mode cloudflare requires --state-dir <dir>');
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
  const { writeBackupArchive } = await loadBackupModule();
  const tables = exportCloudflareTables({
    configOutPath,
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
      execWrangler(['r2', 'object', 'get', `${state.r2BucketName}/${key}`, '--remote', '--file', tmpFile], { capture: true });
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
    workerVersion: PACKAGE_JSON.version,
  });
  console.log(JSON.stringify({ backedUp: true, outDir, format: manifest.format, tables: manifest.tables, blobs: manifest.blobs.length }, null, 2));
}

export async function cmdRestore(_appConfig, flags, deps = {}) {
  const execWrangler = deps.execWrangler ?? runWrangler;
  const dryRun = Boolean(flags['dry-run']);
  const mode = String(flags.mode ?? 'cloudflare');
  const backupDir = flags.in ? resolve(String(flags.in)) : '';
  if (!backupDir) throw new Error('restore requires --in <backup-dir>');

  if (mode === 'selfhost') {
    const dataDir = flags['data-dir'] ? resolve(String(flags['data-dir'])) : '';
    if (!dataDir) throw new Error('restore --mode selfhost requires --data-dir <dir>');
    if (dryRun) {
      console.log(JSON.stringify({ dryRun: true, command: 'restore', mode, backupDir, dataDir }, null, 2));
      return;
    }
    const { restoreSelfhostBackup } = await loadBackupModule();
    const manifest = await restoreSelfhostBackup({ backupDir, dataDir, migrationsDir: MIGRATIONS_DIR });
    console.log(JSON.stringify({ restored: true, dataDir, format: manifest.format, tables: manifest.tables, blobs: manifest.blobs.length }, null, 2));
    return;
  }

  const stateDir = flags['state-dir'] ? resolve(String(flags['state-dir'])) : '';
  if (!stateDir) throw new Error('restore --mode cloudflare requires --state-dir <dir>');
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
  const { generateRestoreSql, verifyBackup } = await loadBackupModule();
  const verified = await verifyBackup(backupDir);
  const { sql } = await generateRestoreSql(backupDir);

  // Refuse non-empty target deployment across EVERY state table before writing anything.
  assertCloudflareTargetEmpty({ configOutPath, execWrangler });

  const sqlPath = join(stateDir, 'restore.generated.sql');
  writeFileSync(sqlPath, sql, { mode: 0o600 });
  execWrangler(['d1', 'execute', 'DB_0', '--remote', '--file', sqlPath, '--config', configOutPath]);

  const backupRoot = resolve(backupDir);
  for (const blob of verified.blobs) {
    // Upload the exact verified entry.file path from the manifest (never reconstructed from sha256).
    const file = resolve(backupRoot, blob.file);
    if (!file.startsWith(`${backupRoot}${sep}`)) {
      throw new Error(`refusing blob path outside backup directory: ${blob.file}`);
    }
    execWrangler(['r2', 'object', 'put', `${state.r2BucketName}/${blob.key}`, '--remote', '--file', file]);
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
