// Single-owner Cloudflare deployment profile: first-owner claim lock, single-shard enforcement,
// strict exact single-origin CORS allowlisting (separate api. and vault. origins), and bearer-only auth.
// Synthetic data only.
import test from 'node:test';
import assert from 'node:assert/strict';
import { config } from '../../dist/env.js';
import { ConfigRefused, readSelfHostConfig } from '../../dist/selfhost/config.js';
import { startHarness, toHex } from './harness.mjs';
import { Enc, hexToBytes, newDevice, putOp, rosterEntry, sign, ZERO_HEX } from './v2-fixtures.mjs';

const API_ORIGIN = 'https://api.ward.example';
const VAULT_ORIGIN = 'https://vault.ward.example';
const CLAIM_SECRET = 'c'.repeat(64);

function singleOwnerEnv(extra = {}) {
  return {
    DEPLOYMENT_MODE: 'single-owner',
    ALLOWED_APPS: 'ward',
    RECOVERY_APP: 'ward',
    ENROLMENT_CLAIM_SECRET: CLAIM_SECRET,
    WEB_ORIGINS: VAULT_ORIGIN,
    ...extra,
  };
}

async function makeRootEntry(account, dev) {
  return rosterEntry({
    account,
    seq: 1,
    action: 'enroll',
    device: dev.device,
    signKey: dev.signKey,
    encKey: dev.encKey,
    signer: dev.device,
    signerPriv: dev.privateKey,
  });
}

function deviceSessionBytes({ account, device, challenge, audience, expiresAt }) {
  return new Enc('rightkit-vault-sync/device-session/1')
    .str(account)
    .str(device)
    .bytes(hexToBytes(challenge))
    .str(audience)
    .u64(expiresAt)
    .finish();
}

test('single-owner profile enforces SHARD_COUNT=1, free-plan max_push_ops=35, and refuses unclaimed sync', async (t) => {
  // Pass shardCount=1 (as single-owner deployments use one D1 database DB_0).
  const h = await startHarness(t, {
    shardCount: 1,
    publicOrigin: API_ORIGIN,
    source: singleOwnerEnv({ SHARD_COUNT: '4', CF_PLAN: 'free' }),
  });

  const health = await h.call('GET', '/v2/sync/health');
  assert.equal(health.status, 200);
  assert.equal(health.json.ok, true);
  assert.equal(health.json.max_push_ops, 35);
  assert.equal(health.json.signature_verify, true);

  // Even with a validly signed sync JWT, an unclaimed single-owner deployment refuses sync routes.
  const token = await h.token('owner-1', 'ward');
  const unclaimed = await h.call('GET', '/v2/sync/roster', { token });
  assert.equal(unclaimed.status, 403);
  assert.equal(unclaimed.json.error.code, 'deployment_unclaimed');

  const unclaimedLog = await h.call('GET', '/v2/sync/log?after=0', { token });
  assert.equal(unclaimedLog.status, 403);
  assert.equal(unclaimedLog.json.error.code, 'deployment_unclaimed');
});

test('first-owner claim requires configured ENROLMENT_CLAIM_SECRET and blocks unauthenticated third parties', async (t) => {
  const hNoSecret = await startHarness(t, {
    shardCount: 1,
    publicOrigin: API_ORIGIN,
    source: singleOwnerEnv({ ENROLMENT_CLAIM_SECRET: '' }),
  });
  const dev = await newDevice();
  const root = await makeRootEntry('owner-1', dev);
  const unconfigured = await hNoSecret.call('POST', '/v2/owner/claim', {
    headers: { authorization: `Claim ${CLAIM_SECRET}` },
    body: { entry: root.json },
  });
  assert.equal(unconfigured.status, 503);
  assert.equal(unconfigured.json.error.code, 'claim_not_configured');

  const h = await startHarness(t, {
    shardCount: 1,
    publicOrigin: API_ORIGIN,
    source: singleOwnerEnv(),
  });

  // Missing auth, wrong secret, Bearer token, Cookie, and query parameter all fail with uniform 401 claim_refused.
  const attempts = [
    await h.call('POST', '/v2/owner/claim', { body: { entry: root.json } }),
    await h.call('POST', '/v2/owner/claim', {
      headers: { authorization: `Claim ${'d'.repeat(64)}` },
      body: { entry: root.json },
    }),
    await h.call('POST', '/v2/owner/claim', {
      headers: { authorization: `Bearer ${CLAIM_SECRET}` },
      body: { entry: root.json },
    }),
    await h.call('POST', '/v2/owner/claim', {
      headers: { cookie: `claim=${CLAIM_SECRET}` },
      body: { entry: root.json },
    }),
    await h.call('POST', `/v2/owner/claim?secret=${CLAIM_SECRET}`, {
      body: { entry: root.json },
    }),
  ];
  for (const res of attempts) {
    assert.equal(res.status, 401);
    assert.equal(res.json.error.code, 'claim_refused');
    assert.equal(res.headers.get('set-cookie'), null);
  }
  assert.equal(await h.countRows('v2_roster', 'owner-1'), 0);
});

test('first-owner claim atomically locks deployment, blocks second claim, and isolates non-owner accounts', async (t) => {
  const h = await startHarness(t, {
    shardCount: 1,
    publicOrigin: API_ORIGIN,
    source: singleOwnerEnv(),
  });
  const dev1 = await newDevice();
  const root1 = await makeRootEntry('owner-1', dev1);

  // Bad signature is rejected without locking the deployment.
  const badSig = {
    ...root1.json,
    signature: (root1.json.signature[0] === '0' ? '1' : '0') + root1.json.signature.slice(1),
  };
  const rejected = await h.call('POST', '/v2/owner/claim', {
    headers: { authorization: `Claim ${CLAIM_SECRET}` },
    body: { entry: badSig },
  });
  assert.equal(rejected.status, 422);
  assert.equal(rejected.json.error.code, 'bad_signature');

  // Legitimate first device claims the deployment.
  const claimed = await h.call('POST', '/v2/owner/claim', {
    headers: { authorization: `Claim ${CLAIM_SECRET}` },
    body: { entry: root1.json },
  });
  assert.equal(claimed.status, 201, JSON.stringify(claimed.json));
  assert.equal(claimed.json.outcome, 'claimed');
  assert.equal(claimed.json.app, 'ward');
  assert.equal(claimed.json.account, 'owner-1');
  assert.equal(claimed.json.device, dev1.device);
  assert.equal(claimed.json.head_seq, 1);
  assert.equal(claimed.json.head_hash, root1.hash);
  assert.ok(typeof claimed.json.token === 'string' && claimed.json.token.split('.').length === 3);

  // Returned token immediately allows pushing an operation.
  const op1 = await putOp({ account: 'owner-1', device: dev1.device, privateKey: dev1.privateKey, counter: 1, item: 'k1' });
  const push = await h.call('POST', '/v2/sync/log/push', {
    token: claimed.json.token,
    body: { ops: [{ seq: 1, prev: ZERO_HEX, op: op1 }] },
  });
  assert.equal(push.status, 200);
  assert.equal(push.json.outcomes[0].status, 'accepted');

  // Any subsequent claim attempt (same device OR stranger, even with original claim secret) gets 409 and no token.
  const dev2 = await newDevice();
  const root2 = await makeRootEntry('stranger', dev2);
  const second = await h.call('POST', '/v2/owner/claim', {
    headers: { authorization: `Claim ${CLAIM_SECRET}` },
    body: { entry: root2.json },
  });
  assert.equal(second.status, 409);
  assert.equal(second.json.error.code, 'deployment_already_claimed');
  assert.equal(second.json.token, undefined);

  const replaySame = await h.call('POST', '/v2/owner/claim', {
    headers: { authorization: `Claim ${CLAIM_SECRET}` },
    body: { entry: root1.json },
  });
  assert.equal(replaySame.status, 409);
  assert.equal(replaySame.json.error.code, 'deployment_already_claimed');

  // A third party without the secret STILL gets uniform 401 (never revealing claim state).
  const unauthAfter = await h.call('POST', '/v2/owner/claim', {
    body: { entry: root2.json },
  });
  assert.equal(unauthAfter.status, 401);
  assert.equal(unauthAfter.json.error.code, 'claim_refused');

  // Another account holding a valid JWT is refused with 403 owner_mismatch.
  const strangerToken = await h.token('stranger', 'ward');
  const mismatch = await h.call('GET', '/v2/sync/log?after=0', { token: strangerToken });
  assert.equal(mismatch.status, 403);
  assert.equal(mismatch.json.error.code, 'owner_mismatch');

  // The claimed root device renews sessions cleanly via /v2/device/challenge + /v2/device/session.
  const ch = await h.call('POST', '/v2/device/challenge', { body: { account: 'owner-1', device: dev1.device } });
  assert.equal(ch.status, 200);
  const sig = await sign(dev1.privateKey, deviceSessionBytes({ account: 'owner-1', device: dev1.device, ...ch.json }));
  const sess = await h.call('POST', '/v2/device/session', {
    body: { account: 'owner-1', device: dev1.device, challenge: ch.json.challenge, signature: toHex(sig) },
  });
  assert.equal(sess.status, 200);
  assert.equal((await h.call('GET', '/v2/sync/roster', { token: sess.json.token })).status, 200);

  // Account erase clears vault data but keeps v2_deployment_owner locked against re-claiming.
  const eraseRes = await h.call('DELETE', '/v1/sync/account', {
    token: sess.json.token,
    headers: { 'x-rightkit-confirm': 'erase-account' },
  });
  assert.equal(eraseRes.status, 200);
  assert.equal(await h.countRows('v2_log', 'owner-1'), 0);
  const afterEraseClaim = await h.call('POST', '/v2/owner/claim', {
    headers: { authorization: `Claim ${CLAIM_SECRET}` },
    body: { entry: root2.json },
  });
  assert.equal(afterEraseClaim.status, 409);
  assert.equal(afterEraseClaim.json.error.code, 'deployment_already_claimed');
});

test('concurrent racing claims on a fresh single-owner deployment admit exactly one winner', async (t) => {
  const h = await startHarness(t, {
    shardCount: 1,
    publicOrigin: API_ORIGIN,
    source: singleOwnerEnv(),
  });
  const racers = await Promise.all(
    ['owner-a', 'owner-b', 'owner-c', 'owner-d'].map(async (account) => {
      const dev = await newDevice();
      const root = await makeRootEntry(account, dev);
      return { account, root };
    }),
  );

  const results = await Promise.all(
    racers.map(({ root }) =>
      h.call('POST', '/v2/owner/claim', {
        headers: { authorization: `Claim ${CLAIM_SECRET}` },
        body: { entry: root.json },
      }),
    ),
  );

  const winners = results.filter((r) => r.status === 201);
  const losers = results.filter((r) => r.status === 409);
  assert.equal(winners.length, 1);
  assert.equal(losers.length, racers.length - 1);
  for (const loser of losers) {
    assert.equal(loser.json.error.code, 'deployment_already_claimed');
  }
});

test('strict exact single-origin CORS allowlisting for separate api. and vault. origins and bearer-only auth', async (t) => {
  const h = await startHarness(t, {
    shardCount: 1,
    publicOrigin: API_ORIGIN,
    source: singleOwnerEnv({ WEB_ORIGINS: VAULT_ORIGIN }),
  });

  // 1. Exact allowed vault. origin preflight gets 204 + allowlisted origin, Vary: Origin, zero credentials.
  const pre = await h.call('OPTIONS', '/v2/sync/log', { headers: { origin: VAULT_ORIGIN } });
  assert.equal(pre.status, 204);
  assert.equal(pre.headers.get('access-control-allow-origin'), VAULT_ORIGIN);
  assert.equal(pre.headers.get('vary'), 'Origin');
  assert.equal(pre.headers.get('access-control-allow-credentials'), null);
  assert.match(pre.headers.get('access-control-allow-headers') ?? '', /authorization/i);

  // 2. Actual /v2 response (including 401 errors) carries exact origin and Vary: Origin.
  const errResp = await h.call('GET', '/v2/sync/log?after=0', { headers: { origin: VAULT_ORIGIN } });
  assert.equal(errResp.status, 401);
  assert.equal(errResp.headers.get('access-control-allow-origin'), VAULT_ORIGIN);
  assert.equal(errResp.headers.get('vary'), 'Origin');
  assert.equal(errResp.headers.get('access-control-allow-credentials'), null);

  // 3. Disallowed, spoofed, subdomain, wrong-scheme, wrong-port, null, and same-origin (api.) NEVER receive ACAO.
  const disallowed = [
    'https://evil.example',
    `${VAULT_ORIGIN}.evil.example`,
    'https://sub.vault.ward.example',
    'http://vault.ward.example',
    'https://vault.ward.example:8443',
    'null',
    '*',
    API_ORIGIN,
  ];
  for (const origin of disallowed) {
    const opt = await h.call('OPTIONS', '/v2/sync/log', { headers: { origin } });
    assert.notEqual(opt.status, 204, `disallowed preflight must not return 204 for ${origin}`);
    assert.equal(opt.headers.get('access-control-allow-origin'), null, `must not reflect ${origin}`);

    const get = await h.call('GET', '/v2/sync/health', { headers: { origin } });
    assert.equal(get.status, 200);
    assert.equal(get.headers.get('access-control-allow-origin'), null, `must not reflect ${origin} on GET`);
    assert.equal(get.headers.get('vary'), 'Origin');
  }

  // 4. /v1 never receives CORS headers even from the allowed vault origin.
  const v1 = await h.call('GET', '/v1/sync/health', { headers: { origin: VAULT_ORIGIN } });
  assert.equal(v1.status, 200);
  assert.equal(v1.headers.get('access-control-allow-origin'), null);

  // 5. Strict bearer-only auth: cookies, query string tokens, and Basic auth are all rejected.
  const token = await h.token('owner-1', 'ward');
  const cookieOnly = await h.call('GET', '/v2/sync/roster', { headers: { cookie: `sync_token=${token}` } });
  assert.equal(cookieOnly.status, 401);
  assert.equal(cookieOnly.json.error.code, 'missing_token');
  assert.equal(cookieOnly.headers.get('set-cookie'), null);

  const queryOnly = await h.call('GET', `/v2/sync/roster?token=${encodeURIComponent(token)}`);
  assert.equal(queryOnly.status, 401);
  assert.equal(queryOnly.json.error.code, 'missing_token');

  const basicOnly = await h.call('GET', '/v2/sync/roster', { headers: { authorization: `Basic ${Buffer.from(`u:${token}`).toString('base64')}` } });
  assert.equal(basicOnly.status, 401);
  assert.equal(basicOnly.json.error.code, 'missing_token');
});

test('single-owner mode fails closed on wildcard or multi-origin WEB_ORIGINS', async (t) => {
  for (const bad of ['*', `${VAULT_ORIGIN},https://other.example`, 'http://vault.ward.example', `${VAULT_ORIGIN}/app`]) {
    const h = await startHarness(t, {
      shardCount: 1,
      publicOrigin: API_ORIGIN,
      source: singleOwnerEnv({ WEB_ORIGINS: bad }),
    });
    const res = await h.call('GET', '/v2/sync/health', { headers: { origin: VAULT_ORIGIN } });
    assert.equal(res.status, 200);
    assert.equal(res.headers.get('access-control-allow-origin'), null, `must fail closed for WEB_ORIGINS=${bad}`);
  }
});

test('multi-tenant deployment returns 404 for /v2/owner/claim', async (t) => {
  const h = await startHarness(t, { shardCount: 1, publicOrigin: API_ORIGIN });
  const res = await h.call('POST', '/v2/owner/claim', { body: { entry: {} } });
  assert.equal(res.status, 404);
});

test('first-owner claim refuses and writes nothing when a root v2_roster row already exists', async (t) => {
  const h = await startHarness(t, {
    shardCount: 1,
    publicOrigin: API_ORIGIN,
    source: singleOwnerEnv(),
  });
  const preExisting = await newDevice();
  const existingRoot = await makeRootEntry('owner-1', preExisting);
  // Pre-populate v2_roster with an existing root entry while v2_deployment_owner is still empty.
  await h.env.DB_0.prepare(
    `INSERT INTO v2_roster (app, account_id, seq, hash, prev_hash, action, device, signer, log_seq, entry, created_at)
     VALUES (?1, ?2, 1, ?3, ?4, 'Enroll', ?5, ?5, 0, ?6, ?7)`,
  )
    .bind('ward', 'owner-1', existingRoot.hash, ZERO_HEX, preExisting.device, JSON.stringify(existingRoot.json), 1000)
    .run();

  const intruder = await newDevice();
  const intruderRoot = await makeRootEntry('owner-1', intruder);
  const res = await h.call('POST', '/v2/owner/claim', {
    headers: { authorization: `Claim ${CLAIM_SECRET}` },
    body: { entry: intruderRoot.json },
  });
  assert.equal(res.status, 409);
  assert.equal(res.json.error.code, 'deployment_already_claimed');
  assert.equal(res.json.token, undefined);

  const ownerCount = await h.env.DB_0.prepare('SELECT COUNT(*) AS n FROM v2_deployment_owner').first('n');
  assert.equal(Number(ownerCount), 0);
  const deviceCount = await h.env.DB_0.prepare('SELECT COUNT(*) AS n FROM v2_devices WHERE device = ?1')
    .bind(intruder.device)
    .first('n');
  assert.equal(Number(deviceCount), 0);
});

test('unknown DEPLOYMENT_MODE fails closed in config(), HTTP fetch, and readSelfHostConfig()', async (t) => {
  assert.throws(
    () => config({ ALLOWED_APPS: 'ward', SYNC_JWT_SECRET: 's'.repeat(40), DEPLOYMENT_MODE: 'single_owner' }),
    (err) => err instanceof Error && err.name === 'DeploymentConfigError',
  );
  assert.throws(
    () =>
      readSelfHostConfig(
        {
          SELFHOST_DATA_DIR: '/synthetic/data',
          SELFHOST_PUBLIC_ORIGIN: API_ORIGIN,
          SYNC_JWT_SECRET: 's'.repeat(40),
          ALLOWED_APPS: 'ward',
          DEPLOYMENT_MODE: 'single_owner',
        },
        'migrations',
      ),
    ConfigRefused,
  );

  // At runtime, an unknown DEPLOYMENT_MODE must fail closed with HTTP 500 instead of falling back to multi-tenant.
  const h = await startHarness(t, {
    shardCount: 1,
    publicOrigin: API_ORIGIN,
    source: { ALLOWED_APPS: 'ward', DEPLOYMENT_MODE: 'single_owner' },
  });
  const health = await h.call('GET', '/v2/sync/health');
  assert.equal(health.status, 500);
  assert.equal(health.json.error.code, 'internal');

  const token = await h.token('owner-1', 'ward');
  const roster = await h.call('GET', '/v2/sync/roster', { token });
  assert.equal(roster.status, 500);
  assert.equal(roster.json.error.code, 'internal');
});
