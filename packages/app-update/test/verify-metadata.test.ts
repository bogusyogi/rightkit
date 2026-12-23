import { describe, expect, it, vi } from 'vitest';
import { createAutoUpdateClient, type RuntimeUpdate } from '../src/index.js';

function patch(install = vi.fn(async () => {})): RuntimeUpdate {
  return { version: '1.2.3', rawJson: { tier: 'patch' }, downloadAndInstall: install };
}

describe('verifyMetadata hook gates an update before it is offered', () => {
  it('rejects the update when the hook returns false, and never installs it', async () => {
    const install = vi.fn(async () => {});
    const onError = vi.fn();
    const client = createAutoUpdateClient({ check: async () => patch(install), verifyMetadata: () => false, onError });

    const status = await client.checkOnce();
    expect(status.kind).toBe('error');
    expect(onError).toHaveBeenCalled();
    expect((await client.installAvailable()).kind).toBe('up_to_date');
    expect(install).not.toHaveBeenCalled();
  });

  it('rejects when the hook throws, passing the update and the check headers', async () => {
    const verify = vi.fn(async () => { throw new Error('bad sig'); });
    const client = createAutoUpdateClient({
      check: async () => patch(),
      getHeaders: () => ({ A: 'b' }),
      verifyMetadata: verify,
    });

    const status = await client.checkOnce();
    expect(status).toMatchObject({ kind: 'error', message: 'bad sig' });
    expect(verify).toHaveBeenCalledWith(expect.objectContaining({ version: '1.2.3' }), { headers: { A: 'b' } });
  });

  it('is a no-op when absent or when it returns true or nothing', async () => {
    for (const verifyMetadata of [undefined, () => true, () => undefined]) {
      const client = createAutoUpdateClient({ check: async () => patch(), verifyMetadata });
      expect((await client.checkOnce()).kind).toBe('available');
    }
  });
});
