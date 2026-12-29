import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  createLicenseLifecycleMonitor,
  dialogForLicenseLifecycle,
  expiredTrialAcknowledgementKey,
  millisecondsUntilLicenseCheck,
  shouldRefreshLicenseFromServer,
  snapshotFromLicenseView,
} from '../dist/index.js';

const WORDS = { appName: 'Example', paidTier: 'Pro', spelling: 'en-US' };

test('expired trial dialog offers purchase or Free continuation', () => {
  assert.deepEqual(
    dialogForLicenseLifecycle({ kind: 'expired_trial', isPro: false, expiresAtUnix: 1_785_456_000 }, WORDS),
    {
      title: 'Your Pro trial has expired',
      body: 'You can purchase Pro or continue using Example for free.',
      primaryAction: 'Purchase Pro',
      secondaryAction: 'Continue for free',
    },
  );
});

test('provisional lifetime checkpoint explains the one required connection', () => {
  assert.deepEqual(
    dialogForLicenseLifecycle({ kind: 'verification_required', isPro: false, confirmationDueAtUnix: 1_786_924_800 }, WORDS),
    {
      title: 'Connect once to verify your purchase',
      body: 'Example needs one internet connection to confirm the purchase was not refunded. After confirmation, your lifetime license works offline.',
      primaryAction: 'Verify purchase',
      secondaryAction: 'Continue with Free',
    },
  );
});

test('clock rollback state stays Free and explains recovery', () => {
  assert.deepEqual(
    dialogForLicenseLifecycle({ kind: 'clock_repair_required', isPro: false, message: 'device clock moved backwards' }, WORDS),
    {
      title: 'Check your device clock',
      body: 'Your device clock moved backwards. Correct the date and time, then connect once so Example can verify the license safely.',
      primaryAction: 'Retry license check',
      secondaryAction: 'Continue with Free',
    },
  );
});

test('older paid records request one online migration without granting Pro', () => {
  const state = { kind: 'migration_required', isPro: false };
  assert.deepEqual(dialogForLicenseLifecycle(state, WORDS), {
    title: 'Connect once to update your license',
    body: 'Example needs one internet connection to move this older license into secure offline lifecycle storage.',
    primaryAction: 'Update license',
    secondaryAction: 'Continue with Free',
  });
  assert.equal(shouldRefreshLicenseFromServer(state, true), true);
});

test('legacy signed records refresh proactively before their old token expires', () => {
  assert.equal(shouldRefreshLicenseFromServer({ kind: 'active_legacy', isPro: true }, true), true);
});

test('active time-bound license schedules an exact local boundary check', () => {
  const state = { kind: 'active_trial', isPro: true, expiresAtUnix: 1_785_456_000 };
  assert.equal(millisecondsUntilLicenseCheck(state, 1_785_455_999_250), 750);
  assert.equal(millisecondsUntilLicenseCheck(state, 1_785_456_000_000), 0);
});

test('expired trial acknowledgement is scoped to the signed entitlement', () => {
  assert.equal(
    expiredTrialAcknowledgementKey({
      kind: 'expired_trial',
      isPro: false,
      entitlementId: 'lic_trial_123',
      expiresAtUnix: 1_785_456_000,
    }),
    'expired_trial:lic_trial_123:1785456000',
  );
  assert.equal(expiredTrialAcknowledgementKey({ kind: 'verification_required', isPro: false }), null);
});

const VIEW = {
  mode: 'configured',
  status: 'active',
  lifecycle: 'lifetime',
  tier: 'pro',
  features: ['feature_a'],
  kind: 'lifetime',
  stage: 'final',
  validUntil: null,
  confirmationDueAt: null,
  staleSince: null,
  licenseIdSuffix: 'ab12',
  busy: false,
  unresolved: false,
  revisionState: 'active',
  message: 'none',
};

test('the native licence view projects onto the UI lifecycle snapshot', () => {
  assert.deepEqual(snapshotFromLicenseView(VIEW), {
    kind: 'active_lifetime',
    isPro: true,
    entitlementId: 'ab12',
    expiresAtUnix: null,
    confirmationDueAtUnix: null,
    message: null,
  });
  // Times are Unix milliseconds in the view and seconds in the snapshot.
  const trial = snapshotFromLicenseView({
    ...VIEW,
    lifecycle: 'trial',
    kind: 'trial',
    stage: 'time_bound',
    validUntil: 1_785_456_000_999,
  });
  assert.equal(trial.kind, 'active_trial');
  assert.equal(trial.expiresAtUnix, 1_785_456_000);
  assert.equal(
    snapshotFromLicenseView({ ...VIEW, lifecycle: 'verification_required', confirmationDueAt: 1_786_924_800_000 })
      .confirmationDueAtUnix,
    1_786_924_800,
  );
});

test('expired, revoked, unlicensed and clock states never show Pro', () => {
  const free = {
    ...VIEW,
    status: 'none',
    lifecycle: 'unlicensed',
    tier: null,
    features: [],
    kind: null,
    stage: null,
    revisionState: 'none',
  };
  assert.deepEqual(
    [free, { ...VIEW, status: 'expired', lifecycle: 'expired' }, { ...VIEW, status: 'revoked', lifecycle: 'revoked' }].map(
      (view) => snapshotFromLicenseView(view).isPro,
    ),
    [false, false, false],
  );
  const kindOf = (lifecycle, status) => snapshotFromLicenseView({ ...VIEW, lifecycle, status }).kind;
  assert.equal(snapshotFromLicenseView(free).kind, 'free');
  assert.equal(kindOf('expired_trial', 'expired'), 'expired_trial');
  assert.equal(kindOf('clock_repair_required', 'unverifiable'), 'clock_repair_required');
  assert.equal(kindOf('migration_required', 'unverifiable'), 'migration_required');
  assert.equal(kindOf('invalid', 'invalid'), 'invalid');
});

test('an unresolved write is a storage error, never Pro; a busy lock keeps the last plan', () => {
  const unresolved = snapshotFromLicenseView({ ...VIEW, unresolved: true, message: 'unresolved' });
  assert.equal(unresolved.kind, 'storage_error');
  assert.equal(unresolved.isPro, false);
  assert.equal(snapshotFromLicenseView({ ...VIEW, busy: true }).isPro, true);
});

test('stopping the monitor while status is pending suppresses callbacks, publication, and timer restart', async () => {
  const origWindow = globalThis.window;
  const origDocument = globalThis.document;
  const origDateNow = Date.now;

  let now = 1_700_000_000_000;
  let nextTimerId = 1;
  const timers = new Map();
  const fakeWindow = {
    addEventListener() {},
    removeEventListener() {},
    setTimeout(fn, delay) {
      const id = nextTimerId++;
      timers.set(id, { fn, dueAt: now + delay });
      return id;
    },
    clearTimeout(id) {
      timers.delete(id);
    },
  };
  const fakeDocument = {
    visibilityState: 'visible',
    addEventListener() {},
    removeEventListener() {},
  };
  const advanceTime = async (ms) => {
    const target = now + ms;
    while (true) {
      let nextEntry = null;
      for (const [id, entry] of timers.entries()) {
        if (entry.dueAt <= target && (!nextEntry || entry.dueAt < nextEntry.entry.dueAt)) {
          nextEntry = { id, entry };
        }
      }
      if (!nextEntry) break;
      now = nextEntry.entry.dueAt;
      timers.delete(nextEntry.id);
      nextEntry.entry.fn();
      await Promise.resolve();
      await Promise.resolve();
    }
    now = target;
  };

  globalThis.window = fakeWindow;
  globalThis.document = fakeDocument;
  Date.now = () => now;
  try {
    let statusCalls = 0;
    let afterChangeCalls = 0;
    const resolvers = [];
    const monitor = createLicenseLifecycleMonitor({
      fallbackMs: 5_000,
      client: {
        status: () => {
          statusCalls += 1;
          return new Promise((resolve) => resolvers.push(resolve));
        },
        refresh: async () => undefined,
        retryPendingReleases: async () => undefined,
      },
      afterChange: () => {
        afterChangeCalls += 1;
      },
    });
    const published = [];
    monitor.subscribe((snap) => published.push(snap.kind));
    assert.deepEqual(published, ['checking']);

    const stop = monitor.start();
    // Flush retryPendingReleases() so status() is called and pending.
    await Promise.resolve();
    await Promise.resolve();
    assert.equal(statusCalls, 1);

    // Stop BEFORE the in-flight status() resolves.
    stop();
    resolvers.shift()(VIEW);
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();

    assert.equal(afterChangeCalls, 0);
    assert.deepEqual(published, ['checking']);
    assert.equal(timers.size, 0);

    // Advancing fake time across two fallback intervals triggers zero further status calls.
    await advanceTime(10_000);
    assert.equal(statusCalls, 1);
    assert.equal(afterChangeCalls, 0);

    // A fresh start() launches its own check cleanly without being blocked by the stopped one.
    const stop2 = monitor.start();
    await Promise.resolve();
    await Promise.resolve();
    assert.equal(statusCalls, 2);
    resolvers.shift()(VIEW);
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    assert.equal(afterChangeCalls, 1);
    assert.deepEqual(published, ['checking', 'active_lifetime']);
    assert.equal(timers.size, 1);
    stop2();
    assert.equal(timers.size, 0);
  } finally {
    Date.now = origDateNow;
    if (origWindow === undefined) delete globalThis.window;
    else globalThis.window = origWindow;
    if (origDocument === undefined) delete globalThis.document;
    else globalThis.document = origDocument;
  }
});
