// Ciphertext backup/export, integrity verification, restore into a fresh deployment,
// tamper detection, and Cloudflare deploy CLI parameterization/dry-run tests. Synthetic data only.
import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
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
import { loadAppConfig, renderSingleOwnerWranglerToml, validateOrigins } from '../../scripts/cf-deploy.mjs';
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
  t.after(() => rm(workDir, { recursive: true, force: true }));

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
  const dst = await startCustomServer(t, dstData);
  t.after(() => dst.close());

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
