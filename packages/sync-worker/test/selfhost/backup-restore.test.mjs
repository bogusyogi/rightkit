// Ciphertext backup/export, integrity verification, restore into a fresh deployment,
// tamper detection, and Cloudflare deploy CLI parameterization/dry-run tests. Synthetic data only.
import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdir, mkdtemp, readFile, rename, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  BACKUP_FORMAT,
  BackupRestoreError,
  BackupVerificationError,
  exportSelfhostBackup,
  generateRestoreSql,
  restoreSelfhostBackup,
  verifyBackup,
} from '../../dist/selfhost/backup.js';
import { openStore } from '../../dist/selfhost/wiring.js';
import { serve } from '../../dist/selfhost/server.js';
import { SqliteD1 } from '../../dist/selfhost/sqlite-d1.js';
import { applyMigrations, readMigrations } from '../../dist/selfhost/migrate.js';
import {
  ALL_STATE_TABLES,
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
} from '../../scripts/cf-deploy.mjs';
import { MIGRATIONS_DIR, SECRET, synth, T0, toHex } from './harness.mjs';
import { Enc, hexToBytes, newDevice, putOp, rosterEntry, sha256, sign, ZERO_HEX } from './v2-fixtures.mjs';

const API_ORIGIN = 'https://api.ward.example';
const VAULT_ORIGIN = 'https://vault.ward.example';
const CLAIM_SECRET = 'b'.repeat(64);
const CF_DEPLOY_SCRIPT = fileURLToPath(new URL('../../scripts/cf-deploy.mjs', import.meta.url));

async function startCustomServer(t, dataDir, sourceExtra = {}) {
  const store = await openStore({
    source: {
      SYNC_JWT_SECRET: SECRET,
      DEPLOYMENT_MODE: 'single-owner',
      ALLOWED_APPS: 'ward',
      RECOVERY_APP: 'ward',
      ENROLMENT_CLAIM_SECRET: CLAIM_SECRET,
      WEB_ORIGINS: VAULT_ORIGIN,
      ...sourceExtra,
    },
    dataDir,
    migrationsDir: MIGRATIONS_DIR,
    shardCount: 1,
    nowMs: T0,
  });
  const running = await serve({
    env: store.env,
    host: '127.0.0.1',
    port: 0,
    publicOrigin: API_ORIGIN,
    compactEveryMs: 86_400_000,
  });
  const close = async () => {
    await running.close();
    store.close();
  };
  const base = `http://127.0.0.1:${running.port}`;
  const call = async (method, path, { token, body, headers = {} } = {}) => {
    const h = { ...headers };
    if (token) h.authorization = `Bearer ${token}`;
    let payload;
    if (body !== undefined) {
      h['content-type'] = 'application/json';
      payload = JSON.stringify(body);
    }
    const res = await fetch(`${base}${path}`, { method, headers: h, body: payload });
    const text = await res.text();
    return { status: res.status, headers: res.headers, json: text ? JSON.parse(text) : null };
  };
  return { base, call, close };
}

test('ciphertext backup exports tables and blobs without secrets and restores cleanly into a fresh deployment', async (t) => {
  const workDir = await mkdtemp(join(tmpdir(), 'rk-sync-backup-test-'));
  let dst;
  t.after(async () => {
    // Windows cannot delete a database that is still open.
    try {
      await dst?.close();
    } finally {
      await rm(workDir, { recursive: true, force: true });
    }
  });

  const srcData = join(workDir, 'src-data');
  const backupDir = join(workDir, 'backup');
  const dstData = join(workDir, 'dst-data');

  const src = await startCustomServer(t, srcData);
  const root = await newDevice();
  const rootEntry = await rosterEntry({
    account: 'owner-acct',
    seq: 1,
    action: 'enroll',
    device: root.device,
    signKey: root.signKey,
    encKey: root.encKey,
    signer: root.device,
    signerPriv: root.privateKey,
  });

  // Claim, push two chained ops, store checkpoint, register recovery state, and upload a sealed file.
  const claim = await src.call('POST', '/v2/owner/claim', {
    headers: { authorization: `Claim ${CLAIM_SECRET}` },
    body: { entry: rootEntry.json },
  });
  assert.equal(claim.status, 201);
  const token = claim.json.token;

  const op1 = await putOp({ account: 'owner-acct', device: root.device, privateKey: root.privateKey, counter: 1, item: 'i1' });
  const p1 = await src.call('POST', '/v2/sync/log/push', { token, body: { ops: [{ seq: 1, prev: ZERO_HEX, op: op1 }] } });
  const link1 = p1.json.outcomes[0].link;

  const op2 = await putOp({ account: 'owner-acct', device: root.device, privateKey: root.privateKey, counter: 2, item: 'i2' });
  const p2 = await src.call('POST', '/v2/sync/log/push', { token, body: { ops: [{ seq: 2, prev: link1, op: op2 }] } });
  const link2 = p2.json.outcomes[0].link;

  const ckBytes = new Enc('rightkit-vault-sync/checkpoint/1')
    .str('owner-acct')
    .str(root.device)
    .u64(1)
    .u64(2)
    .bytes(hexToBytes(link2))
    .u64(1)
    .bytes(hexToBytes(rootEntry.hash))
    .bytes(hexToBytes(ZERO_HEX))
    .finish();
  const ckSig = await sign(root.privateKey, ckBytes);
  const ckRes = await src.call('POST', '/v2/sync/checkpoints', {
    token,
    body: {
      checkpoint: {
        account: 'owner-acct',
        device: root.device,
        counter: 1,
        server_seq: 2,
        chain_link: link2,
        roster_seq: 1,
        roster_hash: rootEntry.hash,
        heads_digest: ZERO_HEX,
        signature: toHex(ckSig),
      },
    },
  });
  assert.equal(ckRes.status, 200);

  const fileId = 'aa'.repeat(16);
  const fileBytes = synth(512, 77);
  const fileSha = toHex(await sha256(fileBytes));
  const up = await fetch(`${src.base}/v2/files/${fileId}`, {
    method: 'POST',
    headers: {
      authorization: `Bearer ${token}`,
      'content-length': String(fileBytes.byteLength),
      'x-rightkit-sha256': fileSha,
    },
    body: fileBytes,
  });
  assert.equal(up.status, 200);
  await src.close();

  // Export ciphertext backup.
  const manifest = await exportSelfhostBackup({ dataDir: srcData, outDir: backupDir });
  assert.equal(manifest.format, BACKUP_FORMAT);
  assert.equal(manifest.tables.v2_deployment_owner.rows, 1);
  assert.equal(manifest.tables.v2_roster.rows, 1);
  assert.equal(manifest.tables.v2_devices.rows, 1);
  assert.equal(manifest.tables.v2_log.rows, 2);
  assert.equal(manifest.blobs.length, 1);

  // Confirm backup contains zero Worker secrets.
  const manifestText = await readFile(join(backupDir, 'manifest.json'), 'utf8');
  assert.ok(!manifestText.includes(SECRET));
  assert.ok(!manifestText.includes(CLAIM_SECRET));

  // Verify SQL generator for Cloudflare D1 restore produces INSERT statements cleanly.
  const { sql } = await generateRestoreSql(backupDir);
  assert.match(sql, /INSERT INTO v2_deployment_owner/);
  assert.match(sql, /INSERT INTO v2_log/);

  // Restore into a brand-new empty directory and serve from it.
  await restoreSelfhostBackup({ backupDir, dataDir: dstData, migrationsDir: MIGRATIONS_DIR, nowMs: T0 });
  dst = await startCustomServer(t, dstData);

  // Third-party claim on the restored deployment MUST still be blocked (owner lock survived restore).
  const intruder = await newDevice();
  const intruderRoot = await rosterEntry({
    account: 'intruder',
    seq: 1,
    action: 'enroll',
    device: intruder.device,
    signKey: intruder.signKey,
    encKey: intruder.encKey,
    signer: intruder.device,
    signerPriv: intruder.privateKey,
  });
  const hijack = await dst.call('POST', '/v2/owner/claim', {
    headers: { authorization: `Claim ${CLAIM_SECRET}` },
    body: { entry: intruderRoot.json },
  });
  assert.equal(hijack.status, 409);
  assert.equal(hijack.json.error.code, 'deployment_already_claimed');

  // Original root device signs in on the restored deployment, verifies log, checkpoint floor, attachment, and pushes op3.
  const ch = await dst.call('POST', '/v2/device/challenge', { body: { account: 'owner-acct', device: root.device } });
  const sessBytes = new Enc('rightkit-vault-sync/device-session/1')
    .str('owner-acct')
    .str(root.device)
    .bytes(hexToBytes(ch.json.challenge))
    .str(API_ORIGIN)
    .u64(ch.json.expiresAt)
    .finish();
  const sess = await dst.call('POST', '/v2/device/session', {
    body: { account: 'owner-acct', device: root.device, challenge: ch.json.challenge, signature: toHex(await sign(root.privateKey, sessBytes)) },
  });
  assert.equal(sess.status, 200);
  const restoredToken = sess.json.token;

  const log = await dst.call('GET', `/v2/sync/log?after=0&device=${root.device}`, { token: restoredToken });
  assert.equal(log.json.head_seq, 2);
  assert.equal(log.json.head_link, link2);
  assert.equal(log.json.floor, 2);
  assert.deepEqual(log.json.ops.map((o) => o.op.op_id), [op1.op_id, op2.op_id]);

  const dl = await fetch(`${dst.base}/v2/files/${fileId}`, { headers: { authorization: `Bearer ${restoredToken}` } });
  assert.equal(dl.status, 200);
  assert.deepEqual(new Uint8Array(await dl.arrayBuffer()), fileBytes);

  const op3 = await putOp({ account: 'owner-acct', device: root.device, privateKey: root.privateKey, counter: 3, item: 'after-restore' });
  const p3 = await dst.call('POST', '/v2/sync/log/push', { token: restoredToken, body: { ops: [{ seq: 3, prev: link2, op: op3 }] } });
  assert.equal(p3.json.outcomes[0].status, 'accepted');
  assert.equal(p3.json.head_seq, 3);

  // Refusing to restore into an already-populated target directory.
  await assert.rejects(
    () => restoreSelfhostBackup({ backupDir, dataDir: dstData, migrationsDir: MIGRATIONS_DIR, nowMs: T0 }),
    BackupRestoreError,
  );
});

test('backup verification fails closed on tampered table checksum, tampered blob, or truncated log', async (t) => {
  const workDir = await mkdtemp(join(tmpdir(), 'rk-sync-tamper-test-'));
  t.after(() => rm(workDir, { recursive: true, force: true }));

  const srcData = join(workDir, 'src');
  const backupDir = join(workDir, 'backup');
  const src = await startCustomServer(t, srcData);
  const root = await newDevice();
  const rootEntry = await rosterEntry({
    account: 'owner-acct',
    seq: 1,
    action: 'enroll',
    device: root.device,
    signKey: root.signKey,
    encKey: root.encKey,
    signer: root.device,
    signerPriv: root.privateKey,
  });
  const claim = await src.call('POST', '/v2/owner/claim', {
    headers: { authorization: `Claim ${CLAIM_SECRET}` },
    body: { entry: rootEntry.json },
  });
  const token = claim.json.token;
  const op1 = await putOp({ account: 'owner-acct', device: root.device, privateKey: root.privateKey, counter: 1, item: 'i1' });
  const p1 = await src.call('POST', '/v2/sync/log/push', { token, body: { ops: [{ seq: 1, prev: ZERO_HEX, op: op1 }] } });
  const link1 = p1.json.outcomes[0].link;
  const ckBytes = new Enc('rightkit-vault-sync/checkpoint/1')
    .str('owner-acct')
    .str(root.device)
    .u64(1)
    .u64(1)
    .bytes(hexToBytes(link1))
    .u64(1)
    .bytes(hexToBytes(rootEntry.hash))
    .bytes(hexToBytes(ZERO_HEX))
    .finish();
  await src.call('POST', '/v2/sync/checkpoints', {
    token,
    body: {
      checkpoint: {
        account: 'owner-acct',
        device: root.device,
        counter: 1,
        server_seq: 1,
        chain_link: link1,
        roster_seq: 1,
        roster_hash: rootEntry.hash,
        heads_digest: ZERO_HEX,
        signature: toHex(await sign(root.privateKey, ckBytes)),
      },
    },
  });
  const fileBytes = synth(64, 3);
  await fetch(`${src.base}/v2/files/${'cc'.repeat(16)}`, {
    method: 'POST',
    headers: {
      authorization: `Bearer ${token}`,
      'content-length': String(fileBytes.byteLength),
      'x-rightkit-sha256': toHex(await sha256(fileBytes)),
    },
    body: fileBytes,
  });
  await src.close();

  const manifest = await exportSelfhostBackup({ dataDir: srcData, outDir: backupDir });

  // 1. Tamper 1 byte in a blob file -> verifyBackup fails closed.
  const blobPath = join(backupDir, manifest.blobs[0].file);
  const origBlob = await readFile(blobPath);
  const badBlob = new Uint8Array(origBlob);
  badBlob[0] ^= 0xff;
  await writeFile(blobPath, badBlob);
  await assert.rejects(() => verifyBackup(backupDir), BackupVerificationError);
  await writeFile(blobPath, origBlob);

  // 2. Tamper table JSON -> checksum mismatch fails closed.
  const logPath = join(backupDir, 'tables/v2_log.json');
  const origLog = await readFile(logPath);
  await writeFile(logPath, Buffer.concat([origLog, Buffer.from(' ')]));
  await assert.rejects(() => verifyBackup(backupDir), BackupVerificationError);
  await writeFile(logPath, origLog);

  // 3. Truncate v2_log AND recompute its manifest hash to simulate a rollback archive below checkpoint floor -> fails closed!
  const emptyLog = Buffer.from('[]\n');
  await writeFile(logPath, emptyLog);
  const tamperedManifest = JSON.parse(await readFile(join(backupDir, 'manifest.json'), 'utf8'));
  tamperedManifest.tables.v2_log.rows = 0;
  tamperedManifest.tables.v2_log.sha256 = toHex(await sha256(emptyLog));
  await writeFile(join(backupDir, 'manifest.json'), `${JSON.stringify(tamperedManifest, null, 2)}\n`);
  await assert.rejects(() => verifyBackup(backupDir), /checkpoint floor/);
});

test('cf-deploy CLI validates separate origins, renders single-owner wrangler TOML, and runs dry-run commands', async (t) => {
  const workDir = await mkdtemp(join(tmpdir(), 'rk-sync-cf-cli-'));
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
  });
  assert.match(toml, /DEPLOYMENT_MODE = "single-owner"/);
  assert.match(toml, /SHARD_COUNT = "1"/);
  assert.match(toml, /binding = "DB_0"/);
  assert.doesNotMatch(toml, /binding = "DB_1"/);
  assert.match(toml, /WEB_ORIGINS = "https:\/\/vault\.example\.com"/);
  assert.match(toml, /ALLOWED_APPS = "ward"/);
  assert.match(toml, /RECOVERY_APP = "ward"/);

  // Dry-run CLI subcommands succeed offline with zero Cloudflare credentials.
  const stateDir = join(workDir, 'state');
  const deployOut = JSON.parse(
    execFileSync('node', [CF_DEPLOY_SCRIPT, 'deploy', '--config', cfgPath, '--domain', 'example.com', '--state-dir', stateDir, '--dry-run'], {
      encoding: 'utf8',
    }),
  );
  assert.equal(deployOut.dryRun, true);
  assert.equal(deployOut.plan.origins.apiOrigin, 'https://api.example.com');
  assert.equal(deployOut.plan.origins.vaultOrigin, 'https://vault.example.com');

  const upgradeOut = JSON.parse(
    execFileSync('node', [CF_DEPLOY_SCRIPT, 'upgrade', '--config', cfgPath, '--state-dir', stateDir, '--dry-run'], {
      encoding: 'utf8',
    }),
  );
  assert.equal(upgradeOut.command, 'upgrade');

  const rollbackOut = JSON.parse(
    execFileSync('node', [CF_DEPLOY_SCRIPT, 'rollback', '--config', cfgPath, '--state-dir', stateDir, '--dry-run'], {
      encoding: 'utf8',
    }),
  );
  assert.equal(rollbackOut.command, 'rollback');
});

test('cf-deploy executes pinned wrangler via process.execPath with shell:false and zero npx', async (t) => {
  const src = await readFile(CF_DEPLOY_SCRIPT, 'utf8');
  assert.doesNotMatch(src, /execFileSync\(\s*['"]npx['"]/);
  assert.doesNotMatch(src, /shell\s*:\s*(?:true|process\.platform)/);

  const workDir = await mkdtemp(join(tmpdir(), 'rk-sync-wrangler-bin-'));
  t.after(() => rm(workDir, { recursive: true, force: true }));

  // Missing node_modules/wrangler fails clearly.
  assert.throws(() => resolveWranglerBin(workDir), /pinned wrangler package not found/);

  // Create a synthetic pinned wrangler binary under node_modules/wrangler/bin/wrangler.js.
  const binDir = join(workDir, 'node_modules', 'wrangler', 'bin');
  await mkdir(binDir, { recursive: true });
  await writeFile(
    join(workDir, 'node_modules', 'wrangler', 'package.json'),
    JSON.stringify({ name: 'wrangler', version: '4.0.0', bin: { wrangler: './bin/wrangler.js' } }),
  );
  const binFile = join(binDir, 'wrangler.js');
  await writeFile(binFile, 'process.stdout.write(JSON.stringify(process.argv.slice(2)));\n');

  const resolved = resolveWranglerBin(workDir);
  assert.equal(resolved, binFile);

  // Arguments containing spaces, quotes, semicolons, and shell command substitution are passed verbatim (shell: false).
  const trickyArgs = [
    'd1',
    'execute',
    '--command',
    "SELECT 'hello world'; $(echo injected)",
    '--file',
    join(workDir, 'path with spaces', 'file;name.bin'),
  ];
  const echoed = JSON.parse(runWrangler(trickyArgs, { capture: true, wranglerBin: resolved }));
  assert.deepEqual(echoed, trickyArgs);
});

test('exportCloudflareTables pages D1 tables by keyset rowid (>1.5 MiB without ENOBUFS) and checks COUNT(*)', async (t) => {
  const workDir = await mkdtemp(join(tmpdir(), 'rk-sync-paged-d1-'));
  t.after(() => rm(workDir, { recursive: true, force: true }));

  // Build 25 rows of ~70 KiB each (~1.75 MiB total, exceeding Node's default 1 MiB maxBuffer if unpaged).
  const bigChunk = 'x'.repeat(70 * 1024);
  const fakeRows = Array.from({ length: 25 }, (_, i) => ({
    __rk_export_rowid: (i + 1) * 10, // sparse monotonic rowids to verify keyset cursoring (not offset!)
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
  assert.deepEqual(
    tables.v2_log.map((r) => r.seq),
    Array.from({ length: 25 }, (_, i) => i + 1),
  );
  // Helper column __rk_export_rowid must be stripped from every exported row.
  assert.equal(tables.v2_log.some((r) => '__rk_export_rowid' in r), false);
  // 25 rows with pageSize=5 must make 6 keyset page queries + 1 COUNT(*) verification query.
  const v2LogPageCalls = calls.filter((a) => a.includes('--command') && a[a.indexOf('--command') + 1].includes('FROM v2_log WHERE rowid >'));
  assert.equal(v2LogPageCalls.length, 6);

  // Count mismatch between paged rows and SELECT COUNT(*) fails closed.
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

test('exportCloudflareTables and R2 listing fail closed on unexpected D1 replies or truncated R2 without cursor', async (t) => {
  const workDir = await mkdtemp(join(tmpdir(), 'rk-sync-fail-closed-'));
  t.after(() => rm(workDir, { recursive: true, force: true }));

  for (const badReply of ['not-json', '{}', '[]', JSON.stringify([{ success: false, results: [] }]), JSON.stringify([{ success: true }])]) {
    assert.throws(() => parseD1Results(badReply, 'test'), Error);
    assert.throws(
      () =>
        exportCloudflareTables({
          configOutPath: join(workDir, 'wrangler.generated.toml'),
          execWrangler: () => badReply,
        }),
      Error,
    );
  }

  // Truncated R2 listing without a continuation cursor must fail closed instead of printing backedUp: true.
  const cfgPath = join(workDir, 'app.json');
  await writeFile(cfgPath, JSON.stringify({ schema: 'rightkit-sync-cf-config/1', productName: 'Ward', appId: 'ward' }));
  const appConfig = loadAppConfig(cfgPath);
  const stateDir = join(workDir, 'state');
  await mkdir(stateDir, { recursive: true });
  await writeFile(
    join(stateDir, 'deployment.json'),
    JSON.stringify({ workerName: 'ward-sync-api', r2BucketName: 'ward-sync-blobs' }),
  );
  const outDir = join(workDir, 'out');

  await assert.rejects(
    () =>
      cmdBackup(
        appConfig,
        { mode: 'cloudflare', 'state-dir': stateDir, out: outDir },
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
  await assert.rejects(() => readFile(join(outDir, 'manifest.json')));
});

test('v2_throttle and rate_limits rows alone do not block selfhost or cloudflare restore', async (t) => {
  assert.equal(ALL_STATE_TABLES.length, 11);
  assert.equal(ALL_STATE_TABLES.includes('v2_throttle'), false);
  assert.equal(ALL_STATE_TABLES.includes('rate_limits'), false);

  const workDir = await mkdtemp(join(tmpdir(), 'rk-sync-throttle-restore-'));
  t.after(() => rm(workDir, { recursive: true, force: true }));

  const srcData = join(workDir, 'src');
  const backupDir = join(workDir, 'backup');
  const dstData = join(workDir, 'dst');

  const src = await startCustomServer(t, srcData);
  const root = await newDevice();
  const rootEntry = await rosterEntry({
    account: 'owner-acct',
    seq: 1,
    action: 'enroll',
    device: root.device,
    signKey: root.signKey,
    encKey: root.encKey,
    signer: root.device,
    signerPriv: root.privateKey,
  });
  await src.call('POST', '/v2/owner/claim', {
    headers: { authorization: `Claim ${CLAIM_SECRET}` },
    body: { entry: rootEntry.json },
  });
  await src.close();
  await exportSelfhostBackup({ dataDir: srcData, outDir: backupDir });

  // Pre-seed target SQLite DB with ephemeral v2_throttle and rate_limits rows (as if strangers hit the fresh URL).
  await mkdir(dstData, { recursive: true });
  const dstDb = new SqliteD1(join(dstData, 'shard-0.sqlite'));
  applyMigrations(dstDb, await readMigrations(MIGRATIONS_DIR), T0);
  dstDb.raw
    .prepare("INSERT INTO v2_throttle (scope, key, window_start, count, strikes, until) VALUES ('ip_owner_claim', 'stranger', 0, 1, 0, 0)")
    .run();
  dstDb.raw
    .prepare("INSERT INTO rate_limits (app, account_id, window_start, count) VALUES ('ward', 'stranger', 0, 1)")
    .run();
  dstDb.close();

  // Selfhost restore succeeds cleanly despite v2_throttle and rate_limits rows.
  const restored = await restoreSelfhostBackup({ backupDir, dataDir: dstData, migrationsDir: MIGRATIONS_DIR, nowMs: T0 });
  assert.equal(restored.tables.v2_deployment_owner.rows, 1);

  // Cloudflare emptiness check succeeds over the 11 durable tables (ignoring v2_throttle and rate_limits).
  assert.doesNotThrow(() =>
    assertCloudflareTargetEmpty({
      configOutPath: join(workDir, 'wrangler.generated.toml'),
      execWrangler: (args) => {
        const sql = args[args.indexOf('--command') + 1];
        assert.ok(!sql.includes('v2_throttle'));
        assert.ok(!sql.includes('rate_limits'));
        return JSON.stringify([{ success: true, results: ALL_STATE_TABLES.map((tbl) => ({ tbl, n: 0 })) }]);
      },
    }),
  );
});

test('deploy with --database-id against a claimed/live DB and fresh stateDir refuses before any secret put', async (t) => {
  const workDir = await mkdtemp(join(tmpdir(), 'rk-sync-dbid-live-'));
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
          execWrangler: (args) => {
            calls.push(args);
            if (args[0] === 'd1' && args[1] === 'execute' && args.includes('--command')) {
              return JSON.stringify([
                {
                  success: true,
                  results: ALL_STATE_TABLES.map((tbl) => ({ tbl, n: tbl === 'v2_deployment_owner' ? 1 : 0 })),
                },
              ]);
            }
            return '';
          },
        },
      ),
    /v2_deployment_owner=1/,
  );

  // Zero `secret put` calls and zero `deploy` calls must have executed.
  assert.equal(calls.filter((a) => a[0] === 'secret' && a[1] === 'put').length, 0);
  assert.equal(calls.filter((a) => a[0] === 'deploy').length, 0);
  await assert.rejects(() => readFile(join(freshStateDir, 'deployment.json')));
});

test('cloudflare backup fails closed when CLOUDFLARE_API_TOKEN or CLOUDFLARE_ACCOUNT_ID is missing', async (t) => {
  const workDir = await mkdtemp(join(tmpdir(), 'rk-sync-cf-backup-fail-'));
  t.after(() => rm(workDir, { recursive: true, force: true }));

  const cfgPath = join(workDir, 'app.json');
  await writeFile(cfgPath, JSON.stringify({ schema: 'rightkit-sync-cf-config/1', productName: 'Ward', appId: 'ward' }));
  const appConfig = loadAppConfig(cfgPath);
  const stateDir = join(workDir, 'state');
  await mkdir(stateDir, { recursive: true });
  await writeFile(
    join(stateDir, 'deployment.json'),
    JSON.stringify({ workerName: 'ward-sync-api', r2BucketName: 'ward-sync-blobs' }),
  );
  const outDir = join(workDir, 'out');

  let wranglerCalls = 0;
  const neverRun = () => {
    wranglerCalls++;
    return '[]';
  };

  await assert.rejects(
    () => cmdBackup(appConfig, { mode: 'cloudflare', 'state-dir': stateDir, out: outDir }, { env: {}, execWrangler: neverRun }),
    /CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID/,
  );
  await assert.rejects(
    () =>
      cmdBackup(
        appConfig,
        { mode: 'cloudflare', 'state-dir': stateDir, out: outDir },
        { env: { CLOUDFLARE_API_TOKEN: 'tok' }, execWrangler: neverRun },
      ),
    /CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID/,
  );
  assert.equal(wranglerCalls, 0);
  await assert.rejects(() => readFile(join(outDir, 'manifest.json')));
});

test('cloudflare restore refuses when ANY state table is non-empty and uploads exact verified entry.file', async (t) => {
  const workDir = await mkdtemp(join(tmpdir(), 'rk-sync-cf-restore-'));
  t.after(() => rm(workDir, { recursive: true, force: true }));

  // 1. Emptiness guard: v2_deployment_owner=0, but v2_roster=1 (and separately v2_pair_slots=1) must fail closed.
  for (const dirtyTable of ['v2_roster', 'v2_pair_slots', 'records']) {
    assert.throws(
      () =>
        assertCloudflareTargetEmpty({
          configOutPath: join(workDir, 'wrangler.generated.toml'),
          execWrangler: () =>
            JSON.stringify([
              {
                results: ALL_STATE_TABLES.map((tbl) => ({ tbl, n: tbl === dirtyTable ? 1 : 0 })),
              },
            ]),
        }),
      new RegExp(`${dirtyTable}=1`),
    );
  }

  // 2. Exact entry.file upload test: build a valid archive, rename blob file to custom verified path, and run cmdRestore.
  const srcData = join(workDir, 'src-data');
  const backupDir = join(workDir, 'backup');
  const src = await startCustomServer(t, srcData);
  const root = await newDevice();
  const rootEntry = await rosterEntry({
    account: 'owner-acct',
    seq: 1,
    action: 'enroll',
    device: root.device,
    signKey: root.signKey,
    encKey: root.encKey,
    signer: root.device,
    signerPriv: root.privateKey,
  });
  const claim = await src.call('POST', '/v2/owner/claim', {
    headers: { authorization: `Claim ${CLAIM_SECRET}` },
    body: { entry: rootEntry.json },
  });
  const fileBytes = synth(128, 19);
  const fileSha = toHex(await sha256(fileBytes));
  await fetch(`${src.base}/v2/files/${'dd'.repeat(16)}`, {
    method: 'POST',
    headers: {
      authorization: `Bearer ${claim.json.token}`,
      'content-length': String(fileBytes.byteLength),
      'x-rightkit-sha256': fileSha,
    },
    body: fileBytes,
  });
  await src.close();

  const manifest = await exportSelfhostBackup({ dataDir: srcData, outDir: backupDir });
  // Rename blob to a custom filename distinct from blobs/<sha256>.bin and update manifest.blobs[0].file.
  const customRel = 'blobs/custom-verified-001.bin';
  await rename(join(backupDir, manifest.blobs[0].file), join(backupDir, customRel));
  manifest.blobs[0].file = customRel;
  await writeFile(join(backupDir, 'manifest.json'), `${JSON.stringify(manifest, null, 2)}\n`);

  const cfgPath = join(workDir, 'app.json');
  await writeFile(cfgPath, JSON.stringify({ schema: 'rightkit-sync-cf-config/1', productName: 'Ward', appId: 'ward' }));
  const appConfig = loadAppConfig(cfgPath);
  const stateDir = join(workDir, 'state');
  await mkdir(stateDir, { recursive: true });
  await writeFile(
    join(stateDir, 'deployment.json'),
    JSON.stringify({ workerName: 'ward-sync-api', r2BucketName: 'ward-sync-blobs' }),
  );

  const recorded = [];
  await cmdRestore(
    appConfig,
    { mode: 'cloudflare', 'state-dir': stateDir, in: backupDir },
    {
      execWrangler: (args) => {
        recorded.push(args);
        if (args[0] === 'd1' && args.includes('--command')) {
          return JSON.stringify([{ results: ALL_STATE_TABLES.map((tbl) => ({ tbl, n: 0 })) }]);
        }
        return '';
      },
    },
  );

  const r2Put = recorded.find((a) => a[0] === 'r2' && a[1] === 'object' && a[2] === 'put');
  assert.ok(r2Put, 'expected wrangler r2 object put call');
  const uploadedFile = r2Put[r2Put.indexOf('--file') + 1];
  assert.equal(uploadedFile, join(backupDir, customRel));
});

test('deploy refuses re-run when deployment.json already exists even with --database-id', async (t) => {
  const workDir = await mkdtemp(join(tmpdir(), 'rk-sync-redeploy-refuse-'));
  t.after(() => rm(workDir, { recursive: true, force: true }));

  const cfgPath = join(workDir, 'app.json');
  await writeFile(cfgPath, JSON.stringify({ schema: 'rightkit-sync-cf-config/1', productName: 'Ward', appId: 'ward' }));
  const appConfig = loadAppConfig(cfgPath);

  const stateDir = join(workDir, 'state');
  await mkdir(stateDir, { recursive: true });
  const existingState = JSON.stringify({ workerName: 'ward-sync-api', d1DatabaseId: '11111111-1111-1111-1111-111111111111' });
  await writeFile(join(stateDir, 'deployment.json'), existingState);

  let wranglerCalls = 0;
  await assert.rejects(
    () =>
      cmdDeploy(
        appConfig,
        {
          domain: 'example.com',
          'state-dir': stateDir,
          'database-id': '11111111-1111-1111-1111-111111111111',
        },
        {
          execWrangler: () => {
            wranglerCalls++;
            return '';
          },
        },
      ),
    /deployment already exists.*upgrade/,
  );
  assert.equal(wranglerCalls, 0);
  assert.equal(await readFile(join(stateDir, 'deployment.json'), 'utf8'), existingState);
});
