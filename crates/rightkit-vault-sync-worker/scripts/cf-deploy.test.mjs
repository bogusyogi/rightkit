// Tests for rightkit-vault-sync-worker Cloudflare deploy/upgrade/rollback CLI, chunked D1
// emptiness checks, keyset-paged D1 export, and portable ciphertext backup/restore (`rightkit-sync-backup/1`).
// Synthetic data only; zero network or Cloudflare deploys.
import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdir, mkdtemp, readFile, realpath, rename, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  BACKUP_FORMAT,
  BackupVerificationError,
  chainLinkHex,
  fromHex,
  generateRestoreSql,
  sha256Hex,
  verifyBackup,
  writeBackupArchive,
} from './backup.mjs';
import {
  ALL_STATE_TABLES,
  D1_EMPTINESS_CHUNK_SIZE,
  assertCloudflareTargetEmpty,
  cmdBackup,
  cmdDeploy,
  cmdRestore,
  exportCloudflareTables,
  loadAppConfig,
  parseD1Results,
  renderSingleOwnerWranglerToml,
  resolveWranglerBin,
  runWrangler,
  validateOrigins,
} from './cf-deploy.mjs';

const SCRIPTS_DIR = dirname(fileURLToPath(import.meta.url));
const CF_DEPLOY_SCRIPT = join(SCRIPTS_DIR, 'cf-deploy.mjs');
const ZERO_HEX = '00'.repeat(32);
const T0 = 1_700_000_000_000;

async function makeTempDir(prefix) {
  const base = await realpath(tmpdir());
  return mkdtemp(join(base, prefix));
}

function buildValidLogRows() {
  const op1Id = '11'.repeat(32);
  const link1 = chainLinkHex(fromHex(ZERO_HEX, 32), 1, fromHex(op1Id, 32));
  const op2Id = '22'.repeat(32);
  const link2 = chainLinkHex(fromHex(link1, 32), 2, fromHex(op2Id, 32));
  return {
    link1,
    link2,
    rows: [
      {
        app: 'ward',
        account_id: 'owner-acct',
        seq: 1,
        op_id: op1Id,
        link: link1,
        prev_link: ZERO_HEX,
        device: 'aa'.repeat(16),
        size_bytes: 16,
        bytes_cum: 16,
        op: '{"kind":"put"}',
        ciphertext: new Uint8Array([1, 2, 3, 4]),
        created_at: T0,
      },
      {
        app: 'ward',
        account_id: 'owner-acct',
        seq: 2,
        op_id: op2Id,
        link: link2,
        prev_link: link1,
        device: 'aa'.repeat(16),
        size_bytes: 20,
        bytes_cum: 36,
        op: '{"kind":"put"}',
        ciphertext: new Uint8Array([5, 6, 7, 8]),
        created_at: T0 + 1,
      },
    ],
  };
}

function buildSampleTables() {
  const { link2, rows: logRows } = buildValidLogRows();
  return {
    link2,
    tables: {
      v2_deployment_owner: [
        { singleton: 1, app: 'ward', account_id: 'owner-acct', root_device: 'aa'.repeat(16), claimed_at: T0 },
      ],
      v2_roster: [
        {
          app: 'ward',
          account_id: 'owner-acct',
          seq: 1,
          hash: '33'.repeat(32),
          prev_hash: ZERO_HEX,
          action: 'enroll',
          device: 'aa'.repeat(16),
          signer: 'aa'.repeat(16),
          log_seq: 0,
          entry: '{"seq":1}',
          created_at: T0,
        },
      ],
      v2_devices: [
        {
          app: 'ward',
          account_id: 'owner-acct',
          device: 'aa'.repeat(16),
          sign_key: '44'.repeat(32),
          enrolled_seq: 1,
          revoked_seq: null,
          revoked_at: null,
          ck_counter: 1,
          ck_seq: 2,
          ck_body: '{"server_seq":2}',
          ck_at: T0 + 2,
        },
      ],
      v2_log: logRows,
      v2_recovery: [],
      zones: [{ app: 'ward', account_id: 'owner-acct', zone: 'notes', last_seq: 1, created_at: T0, floor_seq: 0 }],
      records: [
        {
          app: 'ward',
          account_id: 'owner-acct',
          zone: 'notes',
          name: 'rec-1',
          type: 'Note',
          seq: 1,
          version: 1,
          updated_at: T0,
          deleted_at: null,
          enc: new Uint8Array([9, 8, 7]),
          r2_key: null,
          size_bytes: 3,
          created_at: T0,
          compacted_at: null,
        },
      ],
      erased_accounts: [],
    },
  };
}

test('ciphertext backup writes, verifies, generates D1 restore SQL, and detects tampering', async (t) => {
  const workDir = await makeTempDir('rk-sync-backup-test-');
  t.after(() => rm(workDir, { recursive: true, force: true }));

  const archive1 = join(workDir, 'archive-1');
  const { tables } = buildSampleTables();
  const blobKey = 'ward/owner-acct/v2-files/0123456789abcdef0123456789abcdef';
  const blobBytes = new Uint8Array([0xde, 0xad, 0xbe, 0xef, 0x42]);

  const manifest = await writeBackupArchive({
    outDir: archive1,
    tables,
    blobs: [{ key: blobKey, bytes: blobBytes }],
    deploymentMode: 'single-owner',
    workerVersion: '0.1.0',
  });
  assert.equal(manifest.format, BACKUP_FORMAT);
  assert.equal(manifest.tables.v2_deployment_owner.rows, 1);
  assert.equal(manifest.tables.v2_log.rows, 2);
  assert.equal(manifest.blobs.length, 1);

  const verified = await verifyBackup(archive1);
  assert.equal(verified.blobs.length, 1);
  assert.deepEqual(verified.blobs[0].bytes, blobBytes);

  const { sql } = await generateRestoreSql(archive1);
  assert.match(sql, /INSERT INTO v2_deployment_owner/);
  assert.match(sql, /INSERT INTO v2_log/);
  assert.match(sql, /X'01020304'/);

  // Tamper 1 byte in a blob -> verifyBackup fails closed.
  const blobPath = join(archive1, manifest.blobs[0].file);
  const origBlob = await readFile(blobPath);
  const badBlob = new Uint8Array(origBlob);
  badBlob[0] ^= 0xff;
  await writeFile(blobPath, badBlob);
  await assert.rejects(() => verifyBackup(archive1), BackupVerificationError);
  await writeFile(blobPath, origBlob);

  // Tamper table JSON -> checksum mismatch fails closed.
  const logPath = join(archive1, 'tables/v2_log.json');
  const origLog = await readFile(logPath);
  await writeFile(logPath, Buffer.concat([origLog, Buffer.from(' ')]));
  await assert.rejects(() => verifyBackup(archive1), BackupVerificationError);
  await writeFile(logPath, origLog);

  // Truncate v2_log AND recompute manifest hash -> checkpoint floor check fails closed.
  const emptyLog = Buffer.from('[]\n');
  await writeFile(logPath, emptyLog);
  const tamperedManifest = JSON.parse(await readFile(join(archive1, 'manifest.json'), 'utf8'));
  tamperedManifest.tables.v2_log.rows = 0;
  tamperedManifest.tables.v2_log.sha256 = sha256Hex(emptyLog);
  await writeFile(join(archive1, 'manifest.json'), `${JSON.stringify(tamperedManifest, null, 2)}\n`);
  await assert.rejects(() => verifyBackup(archive1), /checkpoint floor/);
});

test('cf-deploy renders Rust Worker wrangler TOML (2026-04-01, preview_urls=false, no TOMBSTONE_COMPACT_DAYS) and runs dry-run commands', async (t) => {
  const workDir = await makeTempDir('rk-sync-cf-cli-');
  t.after(() => rm(workDir, { recursive: true, force: true }));

  const cfgPath = join(workDir, 'ward-cloudflare.json');
  await writeFile(
    cfgPath,
    JSON.stringify({
      schema: 'rightkit-sync-cf-config/1',
      productName: 'Ward',
      appId: 'ward',
      recoveryApp: 'ward',
      allowedApps: ['ward'],
      defaults: {
        workerName: 'ward-sync-api',
        d1DatabaseName: 'ward-sync-db',
        r2BucketName: 'ward-sync-blobs',
        apiSubdomain: 'api',
        vaultSubdomain: 'vault',
        cfPlan: 'free',
        maxSaveRecords: 35,
      },
    }),
  );

  const cfg = loadAppConfig(cfgPath);
  assert.equal(cfg.appId, 'ward');
  assert.equal(cfg.recoveryApp, 'ward');
  assert.equal(cfg.defaults.maxSaveRecords, 35);

  // Reject identical api and vault origins and wildcards.
  assert.throws(() => validateOrigins({ apiOrigin: 'https://same.example', vaultOrigin: 'https://same.example' }));
  assert.throws(() => validateOrigins({ apiOrigin: 'https://api.example', vaultOrigin: '*' }));

  const toml = renderSingleOwnerWranglerToml({
    appConfig: cfg,
    workerName: 'ward-sync-api',
    d1DatabaseName: 'ward-sync-db',
    d1DatabaseId: '00000000-0000-0000-0000-000000000000',
    r2BucketName: 'ward-sync-blobs',
    vaultOrigin: 'https://vault.example.com',
    customApiHost: 'api.example.com',
    workersDev: false,
    mainPath: '/abs/build/index.js',
  });
  assert.match(toml, /main = "\/abs\/build\/index\.js"/);
  assert.match(toml, /compatibility_date = "2026-04-01"/);
  assert.match(toml, /preview_urls = false/);
  assert.match(toml, /DEPLOYMENT_MODE = "single-owner"/);
  assert.match(toml, /binding = "DB_0"/);
  assert.doesNotMatch(toml, /binding = "DB_1"/);
  assert.doesNotMatch(toml, /TOMBSTONE_COMPACT_DAYS/);
  assert.doesNotMatch(toml, /SHARD_COUNT/);
  assert.match(toml, /WEB_ORIGINS = "https:\/\/vault\.example\.com"/);
  assert.match(toml, /ALLOWED_APPS = "ward"/);
  assert.match(toml, /RECOVERY_APP = "ward"/);

  // Dry-run CLI subcommands succeed offline with zero Cloudflare credentials.
  const stateDir = join(workDir, 'state');
  const deployOut = JSON.parse(
    execFileSync(
      process.execPath,
      [CF_DEPLOY_SCRIPT, 'deploy', '--config', cfgPath, '--domain', 'example.com', '--state-dir', stateDir, '--dry-run'],
      { encoding: 'utf8' },
    ),
  );
  assert.equal(deployOut.dryRun, true);
  assert.equal(deployOut.plan.origins.apiOrigin, 'https://api.example.com');
  assert.equal(deployOut.plan.origins.vaultOrigin, 'https://vault.example.com');
  // Dry-run step plan checks worker absence first and places initial `wrangler deploy` BEFORE `wrangler secret put`.
  assert.match(deployOut.steps[0], /^wrangler deployments list --name ward-sync-api --json$/);
  const deployIdx = deployOut.steps.findIndex((s) => s.startsWith('wrangler deploy '));
  const secretIdx = deployOut.steps.findIndex((s) => s.startsWith('wrangler secret put '));
  assert.ok(deployIdx > 0 && secretIdx > deployIdx, 'initial deploy must precede secret put');

  const upgradeOut = JSON.parse(
    execFileSync(process.execPath, [CF_DEPLOY_SCRIPT, 'upgrade', '--config', cfgPath, '--state-dir', stateDir, '--dry-run'], {
      encoding: 'utf8',
    }),
  );
  assert.equal(upgradeOut.command, 'upgrade');

  const rollbackOut = JSON.parse(
    execFileSync(process.execPath, [CF_DEPLOY_SCRIPT, 'rollback', '--config', cfgPath, '--state-dir', stateDir, '--dry-run'], {
      encoding: 'utf8',
    }),
  );
  assert.equal(rollbackOut.command, 'rollback');
});

test('cf-deploy executes pinned wrangler via process.execPath with shell:false and zero npx', async (t) => {
  const src = await readFile(CF_DEPLOY_SCRIPT, 'utf8');
  assert.doesNotMatch(src, /execFileSync\(\s*['"]npx['"]/);
  assert.doesNotMatch(src, /shell\s*:\s*(?:true|process\.platform)/);

  const workDir = await makeTempDir('rk-sync-wrangler-bin-');
  t.after(() => rm(workDir, { recursive: true, force: true }));

  assert.throws(() => resolveWranglerBin(workDir, { env: {} }), /pinned wrangler package not found/);

  const binDir = join(workDir, 'node_modules', 'wrangler', 'bin');
  await mkdir(binDir, { recursive: true });
  await writeFile(
    join(workDir, 'node_modules', 'wrangler', 'package.json'),
    JSON.stringify({ name: 'wrangler', version: '4.0.0', bin: { wrangler: './bin/wrangler.js' } }),
  );
  const binFile = join(binDir, 'wrangler.js');
  await writeFile(binFile, 'process.stdout.write(JSON.stringify(process.argv.slice(2)));\n');

  const resolved = resolveWranglerBin(workDir, { env: {} });
  assert.equal(resolved, binFile);

  const trickyArgs = [
    'd1',
    'execute',
    '--command',
    "SELECT 'hello world'; $(echo injected)",
    '--file',
    join(workDir, 'path with spaces', 'file;name.bin'),
  ];
  const echoed = JSON.parse(runWrangler(trickyArgs, { cwd: workDir, capture: true, wranglerBin: resolved }));
  assert.deepEqual(echoed, trickyArgs);
});

test('cmdDeploy deploys Worker BEFORE secret put and isolates wrangler cwd to stateDir', async (t) => {
  const workDir = await makeTempDir('rk-sync-deploy-order-');
  t.after(() => rm(workDir, { recursive: true, force: true }));

  const bundleDir = join(workDir, 'bundle');
  await mkdir(bundleDir, { recursive: true });
  await writeFile(join(bundleDir, 'index.js'), 'export default {};\n');

  const cfgPath = join(workDir, 'app.json');
  await writeFile(cfgPath, JSON.stringify({ schema: 'rightkit-sync-cf-config/1', productName: 'Ward', appId: 'ward' }));
  const appConfig = loadAppConfig(cfgPath);
  const stateDir = join(workDir, 'state');

  const calls = [];
  await cmdDeploy(
    appConfig,
    { domain: 'example.com', 'state-dir': stateDir, bundle: bundleDir },
    {
      execWrangler: (args, opts) => {
        calls.push({ args, cwd: opts?.cwd });
        if (args[0] === 'deployments' && args[1] === 'list') {
          const err = new Error('workers.api.error.script_not_found [code: 10007]');
          err.stderr = 'The requested worker does not exist [code: 10007]';
          throw err;
        }
        if (args[0] === 'd1' && args[1] === 'create') {
          return 'database_id = "11111111-1111-1111-1111-111111111111"\n';
        }
        if (args[0] === 'deploy') {
          return 'Deployed https://ward-sync-api.workers.dev\n';
        }
        return '';
      },
    },
  );

  assert.ok(calls.every((c) => c.cwd === stateDir), 'every wrangler call must isolate cwd to stateDir');
  assert.equal(calls[0].args[0], 'deployments');
  assert.equal(calls[0].args[1], 'list');
  const deployIdx = calls.findIndex((c) => c.args[0] === 'deploy');
  const jwtSecretIdx = calls.findIndex((c) => c.args[0] === 'secret' && c.args[2] === 'SYNC_JWT_SECRET');
  const claimSecretIdx = calls.findIndex((c) => c.args[0] === 'secret' && c.args[2] === 'ENROLMENT_CLAIM_SECRET');
  assert.ok(deployIdx >= 0, 'deploy must run');
  assert.ok(jwtSecretIdx > deployIdx, 'SYNC_JWT_SECRET must be uploaded after initial deploy');
  assert.ok(claimSecretIdx > deployIdx, 'ENROLMENT_CLAIM_SECRET must be uploaded after initial deploy');
});

test('cmdDeploy refuses existing or unclear Worker name before d1 create, deploy, or secret put', async (t) => {
  const workDir = await makeTempDir('rk-sync-existing-worker-');
  t.after(() => rm(workDir, { recursive: true, force: true }));

  const cfgPath = join(workDir, 'app.json');
  await writeFile(cfgPath, JSON.stringify({ schema: 'rightkit-sync-cf-config/1', productName: 'Ward', appId: 'ward' }));
  const appConfig = loadAppConfig(cfgPath);

  // 1. Existing Worker name (no deployment.json in stateDir, no --database-id): refuse with upgrade / --database-id guidance.
  const existingCalls = [];
  await assert.rejects(
    () =>
      cmdDeploy(
        appConfig,
        { domain: 'example.com', 'state-dir': join(workDir, 'fresh-dir-1') },
        {
          skipBundleCheck: true,
          execWrangler: (args) => {
            existingCalls.push(args);
            if (args[0] === 'deployments' && args[1] === 'list') {
              return JSON.stringify([{ id: 'existing-dep-1' }]);
            }
            return '';
          },
        },
      ),
    (err) =>
      /already exists on Cloudflare/.test(err.message) &&
      /`upgrade`/.test(err.message) &&
      /--database-id/.test(err.message),
  );
  assert.equal(existingCalls.length, 1);
  assert.equal(existingCalls.filter((a) => a[0] === 'd1' && a[1] === 'create').length, 0);
  assert.equal(existingCalls.filter((a) => a[0] === 'r2').length, 0);
  assert.equal(existingCalls.filter((a) => a[0] === 'deploy').length, 0);
  assert.equal(existingCalls.filter((a) => a[0] === 'secret').length, 0);

  // 2. Unclear / generic error messages (including "command not found" and "account does not exist"):
  //    only explicit Cloudflare code 10007 / script_not_found may proceed; everything else fails closed.
  for (const [idx, errMsg] of [
    'ECONNRESET: Cloudflare API unreachable',
    'wrangler: command not found',
    'account does not exist',
  ].entries()) {
    const unclearCalls = [];
    await assert.rejects(
      () =>
        cmdDeploy(
          appConfig,
          { domain: 'example.com', 'state-dir': join(workDir, `fresh-dir-unclear-${idx}`) },
          {
            skipBundleCheck: true,
            execWrangler: (args) => {
              unclearCalls.push(args);
              throw new Error(errMsg);
            },
          },
        ),
      (err) =>
        /could not verify whether worker/.test(err.message) &&
        /`upgrade`/.test(err.message) &&
        /--database-id/.test(err.message),
    );
    assert.equal(unclearCalls.length, 1);
    assert.equal(unclearCalls.filter((a) => a[0] === 'd1' && a[1] === 'create').length, 0);
    assert.equal(unclearCalls.filter((a) => a[0] === 'deploy').length, 0);
    assert.equal(unclearCalls.filter((a) => a[0] === 'secret').length, 0);
  }
});

test(
  'writeBackupArchive enforces 0700 directory modes and 0600 file modes on Unix',
  { skip: process.platform === 'win32' },
  async (t) => {
    const workDir = await makeTempDir('rk-sync-backup-perms-');
    t.after(() => rm(workDir, { recursive: true, force: true }));

    const outDir = join(workDir, 'archive');
    const { tables } = buildSampleTables();
    const manifest = await writeBackupArchive({
      outDir,
      tables,
      blobs: [{ key: 'ward/owner-acct/v2-files/0123456789abcdef0123456789abcdef', bytes: new Uint8Array([1, 2, 3]) }],
    });

    for (const dirPath of [outDir, join(outDir, 'tables'), join(outDir, 'blobs')]) {
      assert.equal((await stat(dirPath)).mode & 0o777, 0o700, `expected 0700 on ${dirPath}`);
    }
    const filesToCheck = [
      join(outDir, 'manifest.json'),
      ...Object.values(manifest.tables).map((entry) => join(outDir, entry.file)),
      ...manifest.blobs.map((entry) => join(outDir, entry.file)),
    ];
    for (const filePath of filesToCheck) {
      assert.equal((await stat(filePath)).mode & 0o777, 0o600, `expected 0600 on ${filePath}`);
    }
  },
);

test('assertCloudflareTargetEmpty chunks D1 checks into <= 4 UNION ALL tables per query and excludes throttle tables', async (t) => {
  assert.equal(ALL_STATE_TABLES.length, 11);
  assert.equal(D1_EMPTINESS_CHUNK_SIZE, 4);
  assert.equal(ALL_STATE_TABLES.includes('v2_throttle'), false);
  assert.equal(ALL_STATE_TABLES.includes('rate_limits'), false);

  const workDir = await makeTempDir('rk-sync-empty-chunks-');
  t.after(() => rm(workDir, { recursive: true, force: true }));

  const queries = [];
  assertCloudflareTargetEmpty({
    configOutPath: join(workDir, 'wrangler.generated.toml'),
    execWrangler: (args) => {
      const sql = args[args.indexOf('--command') + 1];
      queries.push(sql);
      assert.ok(!sql.includes('v2_throttle'));
      assert.ok(!sql.includes('rate_limits'));
      const tablesInQuery = [...sql.matchAll(/SELECT '([a-z0-9_]+)' AS tbl/g)].map((m) => m[1]);
      assert.ok(tablesInQuery.length >= 1 && tablesInQuery.length <= 4, `chunk exceeded 4 tables: ${tablesInQuery.length}`);
      return JSON.stringify([{ success: true, results: tablesInQuery.map((tbl) => ({ tbl, n: 0 })) }]);
    },
  });
  assert.equal(queries.length, 3, '11 tables in chunks of 4 must run 3 D1 queries');

  for (const dirtyTable of ['v2_roster', 'v2_pair_slots', 'records']) {
    assert.throws(
      () =>
        assertCloudflareTargetEmpty({
          configOutPath: join(workDir, 'wrangler.generated.toml'),
          execWrangler: (args) => {
            const sql = args[args.indexOf('--command') + 1];
            const tablesInQuery = [...sql.matchAll(/SELECT '([a-z0-9_]+)' AS tbl/g)].map((m) => m[1]);
            return JSON.stringify([
              { success: true, results: tablesInQuery.map((tbl) => ({ tbl, n: tbl === dirtyTable ? 1 : 0 })) },
            ]);
          },
        }),
      (err) => new RegExp(`${dirtyTable}=1`).test(err.message) && /use a new empty database/.test(err.message),
    );
  }
});

test('exportCloudflareTables pages D1 tables by keyset rowid (>1.5 MiB without ENOBUFS) and checks COUNT(*)', async (t) => {
  const workDir = await makeTempDir('rk-sync-paged-d1-');
  t.after(() => rm(workDir, { recursive: true, force: true }));

  const bigChunk = 'x'.repeat(70 * 1024);
  const fakeRows = Array.from({ length: 25 }, (_, i) => ({
    __rk_export_rowid: (i + 1) * 10,
    app: 'ward',
    account_id: 'owner-1',
    seq: i + 1,
    op_id: String(i + 1).padStart(64, '0'),
    link: String(i + 1).padStart(64, 'a'),
    prev_link: String(i).padStart(64, 'a'),
    device: '00'.repeat(16),
    size_bytes: bigChunk.length,
    bytes_cum: (i + 1) * bigChunk.length,
    op: bigChunk,
    ciphertext: null,
    created_at: T0 + i,
  }));
  const dataPath = join(workDir, 'rows.json');
  await writeFile(dataPath, JSON.stringify(fakeRows));

  const fakeWrangler = join(workDir, 'fake-wrangler.mjs');
  await writeFile(
    fakeWrangler,
    `import { readFileSync } from 'node:fs';
const args = process.argv.slice(2);
const cmdIdx = args.indexOf('--command');
const sql = args[cmdIdx + 1] ?? '';
const rows = JSON.parse(readFileSync(${JSON.stringify(dataPath)}, 'utf8'));
const countMatch = /^SELECT COUNT\\(\\*\\) AS n FROM ([a-z0-9_]+);$/.exec(sql);
if (countMatch) {
  const table = countMatch[1];
  process.stdout.write(JSON.stringify([{ success: true, results: [{ n: table === 'v2_log' ? rows.length : 0 }] }]));
  process.exit(0);
}
const pageMatch = /^SELECT rowid AS __rk_export_rowid, \\* FROM ([a-z0-9_]+) WHERE rowid > (\\d+) ORDER BY rowid ASC LIMIT (\\d+);$/.exec(sql);
if (!pageMatch) { console.error('unexpected sql: ' + sql); process.exit(2); }
const [, table, lastStr, limitStr] = pageMatch;
const last = Number(lastStr);
const limit = Number(limitStr);
const all = table === 'v2_log' ? rows : [];
const page = all.filter((r) => r.__rk_export_rowid > last).slice(0, limit);
process.stdout.write(JSON.stringify([{ success: true, results: page }]));
`,
  );

  const calls = [];
  const tables = exportCloudflareTables({
    configOutPath: join(workDir, 'wrangler.generated.toml'),
    pageSize: 5,
    execWrangler: (args, opts) => {
      calls.push(args);
      return runWrangler(args, { ...opts, wranglerBin: fakeWrangler });
    },
  });

  assert.equal(tables.v2_log.length, 25);
  assert.equal(tables.v2_log.some((r) => '__rk_export_rowid' in r), false);
  const v2LogPageCalls = calls.filter((a) => a.includes('--command') && a[a.indexOf('--command') + 1].includes('FROM v2_log WHERE rowid >'));
  assert.equal(v2LogPageCalls.length, 6);

  assert.throws(
    () =>
      exportCloudflareTables({
        configOutPath: join(workDir, 'wrangler.generated.toml'),
        pageSize: 5,
        execWrangler: (args) => {
          const sql = args[args.indexOf('--command') + 1];
          if (sql.startsWith('SELECT COUNT(*) AS n FROM v2_log')) {
            return JSON.stringify([{ success: true, results: [{ n: 3 }] }]);
          }
          if (sql.startsWith('SELECT COUNT(*)')) {
            return JSON.stringify([{ success: true, results: [{ n: 0 }] }]);
          }
          return JSON.stringify([{ success: true, results: [] }]);
        },
      }),
    /export count mismatch for v2_log/,
  );
});

test('deploy refuses --database-id against a non-empty DB and refuses re-run when deployment.json exists', async (t) => {
  const workDir = await makeTempDir('rk-sync-dbid-live-');
  t.after(() => rm(workDir, { recursive: true, force: true }));

  const cfgPath = join(workDir, 'app.json');
  await writeFile(cfgPath, JSON.stringify({ schema: 'rightkit-sync-cf-config/1', productName: 'Ward', appId: 'ward' }));
  const appConfig = loadAppConfig(cfgPath);
  const freshStateDir = join(workDir, 'lost-and-recreated-state');

  const calls = [];
  await assert.rejects(
    () =>
      cmdDeploy(
        appConfig,
        {
          domain: 'example.com',
          'state-dir': freshStateDir,
          'database-id': '22222222-2222-2222-2222-222222222222',
        },
        {
          skipBundleCheck: true,
          execWrangler: (args) => {
            calls.push(args);
            if (args[0] === 'd1' && args[1] === 'execute' && args.includes('--command')) {
              const sql = args[args.indexOf('--command') + 1];
              const tablesInQuery = [...sql.matchAll(/SELECT '([a-z0-9_]+)' AS tbl/g)].map((m) => m[1]);
              return JSON.stringify([
                {
                  success: true,
                  results: tablesInQuery.map((tbl) => ({ tbl, n: tbl === 'v2_deployment_owner' ? 1 : 0 })),
                },
              ]);
            }
            return '';
          },
        },
      ),
    /v2_deployment_owner=1/,
  );
  assert.equal(calls.filter((a) => a[0] === 'secret' && a[1] === 'put').length, 0);
  assert.equal(calls.filter((a) => a[0] === 'deploy').length, 0);

  // Re-run over existing deployment.json refuses before running wrangler.
  const existingStateDir = join(workDir, 'existing');
  await mkdir(existingStateDir, { recursive: true });
  await writeFile(join(existingStateDir, 'deployment.json'), JSON.stringify({ workerName: 'ward-sync-api' }));
  let ran = 0;
  await assert.rejects(
    () =>
      cmdDeploy(
        appConfig,
        { domain: 'example.com', 'state-dir': existingStateDir },
        {
          skipBundleCheck: true,
          execWrangler: () => {
            ran++;
            return '';
          },
        },
      ),
    /deployment already exists.*upgrade/,
  );
  assert.equal(ran, 0);
});

test('cloudflare backup fails closed without CF credentials or truncated R2 cursor; restore uploads exact verified entry.file', async (t) => {
  const workDir = await makeTempDir('rk-sync-cf-backup-restore-');
  t.after(() => rm(workDir, { recursive: true, force: true }));

  for (const badReply of ['not-json', '{}', '[]', JSON.stringify([{ success: false, results: [] }]), JSON.stringify([{ success: true }])]) {
    assert.throws(() => parseD1Results(badReply, 'test'), Error);
  }

  const cfgPath = join(workDir, 'app.json');
  await writeFile(cfgPath, JSON.stringify({ schema: 'rightkit-sync-cf-config/1', productName: 'Ward', appId: 'ward' }));
  const appConfig = loadAppConfig(cfgPath);
  const stateDir = join(workDir, 'state');
  await mkdir(stateDir, { recursive: true });
  await writeFile(join(stateDir, 'deployment.json'), JSON.stringify({ workerName: 'ward-sync-api', r2BucketName: 'ward-sync-blobs' }));

  await assert.rejects(
    () => cmdBackup(appConfig, { mode: 'cloudflare', 'state-dir': stateDir, out: join(workDir, 'out') }, { env: {} }),
    /CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID/,
  );

  await assert.rejects(
    () =>
      cmdBackup(
        appConfig,
        { mode: 'cloudflare', 'state-dir': stateDir, out: join(workDir, 'out2') },
        {
          env: { CLOUDFLARE_API_TOKEN: 'tok', CLOUDFLARE_ACCOUNT_ID: 'acct' },
          execWrangler: (args) => {
            const sql = args[args.indexOf('--command') + 1];
            if (sql.startsWith('SELECT COUNT(*)')) return JSON.stringify([{ success: true, results: [{ n: 0 }] }]);
            return JSON.stringify([{ success: true, results: [] }]);
          },
          fetchImpl: async () => ({
            ok: true,
            status: 200,
            json: async () => ({
              success: true,
              result: [{ key: 'ward/owner/v2-files/01' }],
              result_info: { is_truncated: true },
            }),
          }),
        },
      ),
    /truncated without a continuation cursor/,
  );

  // Exact entry.file upload test on restore.
  const backupDir = join(workDir, 'backup');
  const { tables } = buildSampleTables();
  const manifest = await writeBackupArchive({
    outDir: backupDir,
    tables,
    blobs: [{ key: 'ward/owner-acct/v2-files/dddddddddddddddddddddddddddddddd', bytes: new Uint8Array([1, 2, 3]) }],
  });
  const customRel = 'blobs/custom-verified-001.bin';
  await rename(join(backupDir, manifest.blobs[0].file), join(backupDir, customRel));
  manifest.blobs[0].file = customRel;
  await writeFile(join(backupDir, 'manifest.json'), `${JSON.stringify(manifest, null, 2)}\n`);

  const recorded = [];
  await cmdRestore(
    appConfig,
    { mode: 'cloudflare', 'state-dir': stateDir, in: backupDir },
    {
      execWrangler: (args) => {
        recorded.push(args);
        if (args[0] === 'd1' && args.includes('--command')) {
          const sql = args[args.indexOf('--command') + 1];
          const tablesInQuery = [...sql.matchAll(/SELECT '([a-z0-9_]+)' AS tbl/g)].map((m) => m[1]);
          return JSON.stringify([{ success: true, results: tablesInQuery.map((tbl) => ({ tbl, n: 0 })) }]);
        }
        return '';
      },
    },
  );
  const r2Put = recorded.find((a) => a[0] === 'r2' && a[1] === 'object' && a[2] === 'put');
  assert.ok(r2Put, 'expected wrangler r2 object put call');
  assert.equal(r2Put[r2Put.indexOf('--file') + 1], join(backupDir, customRel));

  // Mid-restore failure explicitly instructs operator to use a new empty database.
  await assert.rejects(
    () =>
      cmdRestore(
        appConfig,
        { mode: 'cloudflare', 'state-dir': stateDir, in: backupDir },
        {
          execWrangler: (args) => {
            if (args[0] === 'd1' && args.includes('--command')) {
              const sql = args[args.indexOf('--command') + 1];
              const tablesInQuery = [...sql.matchAll(/SELECT '([a-z0-9_]+)' AS tbl/g)].map((m) => m[1]);
              return JSON.stringify([{ success: true, results: tablesInQuery.map((tbl) => ({ tbl, n: 0 })) }]);
            }
            if (args[0] === 'r2' && args[1] === 'object' && args[2] === 'put') {
              throw new Error('R2 timeout');
            }
            return '';
          },
        },
      ),
    /use a new empty database/,
  );
});
