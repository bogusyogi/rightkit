import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import { createLicenseClient, LicenseClientError, licenseMessage } from './index.js';
import type { LicenseInvoke, LicenseListen, LicenseView } from './index.js';

// Made-up native view. The native side owns persistence and authorization; the client only projects it.
const sentinel = 'SECRET_RENDERER_REDACTION_SENTINEL';
const view: LicenseView = {
  mode: 'configured',
  status: 'active',
  lifecycle: 'active',
  tier: 'pro',
  features: ['export'],
  kind: 'term',
  stage: 'final',
  validUntil: 1_800_000_000_000,
  confirmationDueAt: null,
  staleSince: null,
  licenseIdSuffix: 'ab12',
  busy: false,
  unresolved: false,
  revisionState: 'active',
  message: 'unknown',
};
const listen: LicenseListen = async () => () => {};
function reply(value: unknown): LicenseInvoke {
  return async <T>() => value as T;
}
async function caught(run: () => Promise<unknown>): Promise<unknown> {
  try {
    await run();
  } catch (error) {
    return error;
  }
  assert.fail('expected a rejection');
}

describe('native invoke client', () => {
  it('uses frozen commands & input names only', async () => {
    const calls: Array<[string, Record<string, unknown> | undefined]> = [];
    const invoke: LicenseInvoke = async <T>(command: string, args?: Record<string, unknown>) => {
      calls.push([command, args]);
      if (command === 'rightkit_license_refresh') return { view, outcome: 'refreshed' } as T;
      if (command === 'rightkit_license_request_trial') return { accepted: true, message: 'trialRequested' } as T;
      return view as T;
    };
    const client = createLicenseClient({ invoke, listen });
    await client.status();
    await client.activate('key');
    await client.refresh();
    await client.requestTrial('qa@example.test');
    await client.deactivate();
    assert.deepEqual(calls, [
      ['rightkit_license_status', undefined],
      ['rightkit_license_activate', { key: 'key' }],
      ['rightkit_license_refresh', undefined],
      ['rightkit_license_request_trial', { email: 'qa@example.test' }],
      ['rightkit_license_deactivate', undefined],
    ]);
  });

  it('projects safe response fields without secret-bearing extras', async () => {
    const client = createLicenseClient({ invoke: reply({ ...view, activationToken: sentinel, arbitrary: sentinel }), listen });
    assert.deepEqual(await client.status(), view);
    assert.equal(JSON.stringify(await client.status()).includes(sentinel), false);
  });

  for (const lifecycle of ['notNative', null, 1]) {
    it(`rejects malformed lifecycle ${String(lifecycle)}`, async () => {
      const client = createLicenseClient({ invoke: reply({ ...view, lifecycle }), listen });
      const error = (await caught(() => client.status())) as LicenseClientError;
      assert.equal(error.code, 'unknown');
      assert.equal(error.message, 'Something went wrong.');
    });
  }

  for (const validUntil of [NaN, Infinity, 1.5, Number.MAX_SAFE_INTEGER]) {
    it(`rejects invalid timestamp ${validUntil}`, async () => {
      const client = createLicenseClient({ invoke: reply({ ...view, validUntil }), listen });
      assert.ok((await caught(() => client.status())) instanceof LicenseClientError);
    });
  }

  const unknownRejections: Array<[string, unknown]> = [
    ['a string', sentinel],
    ['an Error', new Error(sentinel)],
    ['an unknown code', { code: sentinel, message: sentinel }],
    ['a known code with extra fields', { code: 'network', message: sentinel, body: sentinel }],
  ];
  for (const [name, failure] of unknownRejections) {
    it(`redacts unknown rejection: ${name}`, async () => {
      const invoke: LicenseInvoke = async () => {
        throw failure;
      };
      const error = await caught(() => createLicenseClient({ invoke, listen }).status());
      assert.ok(error instanceof LicenseClientError);
      assert.equal(String(error), 'LicenseClientError: Something went wrong.');
      assert.equal(JSON.stringify(error).includes(sentinel), false);
      assert.equal((error as Error).cause, undefined);
    });
  }

  it('maps known codes to fixed text & discards unknown message codes', async () => {
    assert.equal(licenseMessage('unknown'), 'Something went wrong.');
    assert.equal(licenseMessage(sentinel), 'Something went wrong.');
    const invoke: LicenseInvoke = async () => {
      throw { code: 'rejected', reason: 'deviceLimit', message: 'deviceLimit', detail: sentinel };
    };
    const error = (await caught(() => createLicenseClient({ invoke, listen }).status())) as LicenseClientError;
    assert.equal(error.code, 'rejected');
    assert.equal(error.reason, 'deviceLimit');
    assert.equal(error.message, licenseMessage('deviceLimit'));
  });

  it('projects trial & refresh results', async () => {
    const invoke: LicenseInvoke = async <T>(command: string) =>
      (command === 'rightkit_license_refresh'
        ? { view: { ...view, secret: sentinel }, outcome: 'stale', secret: sentinel }
        : { accepted: false, message: sentinel, secret: sentinel }) as T;
    const client = createLicenseClient({ invoke, listen });
    assert.deepEqual(await client.refresh(), { view, outcome: 'stale' });
    assert.deepEqual(await client.requestTrial('qa@example.test'), { accepted: false, message: 'unknown' });
  });

  it('cleans up once after malformed event before async registration resolves', async () => {
    let releases = 0;
    const release = () => {
      releases += 1;
    };
    let callbacks = 0;
    const errors: LicenseClientError[] = [];
    const synchronous: LicenseListen = async <T>(_event: string, callback: (event: { payload: T }) => void) => {
      callback({ payload: { view: { lifecycle: sentinel } } as T });
      return release;
    };
    const stop = await createLicenseClient({ invoke: reply(null), listen: synchronous }).onChange(
      () => {
        callbacks += 1;
      },
      (error) => errors.push(error),
    );
    stop();
    assert.equal(releases, 1);
    assert.equal(callbacks, 0);
    assert.equal(errors[0]?.message, 'Something went wrong.');
  });

  it('projects events & returns idempotent cleanup', async () => {
    // Cast, so tsc does not narrow to `undefined`: the assignment happens inside the listener below.
    let emit = undefined as ((event: { payload: unknown }) => void) | undefined;
    let unlistens = 0;
    const retained: LicenseListen = async <T>(_event: string, callback: (event: { payload: T }) => void) => {
      emit = callback as (event: { payload: unknown }) => void;
      return () => {
        unlistens += 1;
      };
    };
    const received: LicenseView[] = [];
    const stop = await createLicenseClient({ invoke: reply(view), listen: retained }).onChange((next) => received.push(next));
    emit?.({ payload: { view } });
    assert.equal(received.length, 1);
    stop();
    stop();
    assert.equal(unlistens, 1);
    emit?.({ payload: { view } });
    assert.equal(received.length, 1);
  });
});
