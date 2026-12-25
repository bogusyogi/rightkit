import { describe, expect, it, vi } from 'vitest';
import { createAutoUpdateClient, type RuntimeUpdate } from '../src/index.js';
import { relaunchForUpdate } from '../src/native/index.js';

function patch(install = vi.fn(async () => {})): RuntimeUpdate {
  return { version: '1.2.3', rawJson: { tier: 'patch' }, downloadAndInstall: install };
}

describe('relaunchAfterInstall', () => {
  it('does not relaunch by default, even with a relaunch callback', async () => {
    const relaunch = vi.fn();
    const client = createAutoUpdateClient({ check: async () => patch(), relaunch });
    await client.checkOnce();
    expect((await client.installAvailable()).kind).toBe('ready');
    expect(relaunch).not.toHaveBeenCalled();
  });

  it('relaunches after ready when enabled', async () => {
    const order: string[] = [];
    const relaunch = vi.fn(() => { order.push('relaunch'); });
    const client = createAutoUpdateClient({
      check: async () => patch(),
      relaunch,
      relaunchAfterInstall: true,
      onStatus: (s) => order.push(s.kind),
    });
    await client.checkOnce();
    await client.installAvailable();
    expect(order.slice(-2)).toEqual(['ready', 'relaunch']);
  });

  it('does not relaunch when the install fails', async () => {
    const relaunch = vi.fn();
    const client = createAutoUpdateClient({
      check: async () => patch(vi.fn(async () => { throw new Error('disk'); })),
      relaunch,
      relaunchAfterInstall: true,
    });
    await client.checkOnce();
    expect((await client.installAvailable()).kind).toBe('error');
    expect(relaunch).not.toHaveBeenCalled();
  });

  it('reports a relaunch failure as an error status', async () => {
    const onError = vi.fn();
    const client = createAutoUpdateClient({
      check: async () => patch(),
      relaunch: () => { throw new Error('no relaunch'); },
      relaunchAfterInstall: true,
      onError,
    });
    await client.checkOnce();
    expect(await client.installAvailable()).toMatchObject({ kind: 'error', message: 'no relaunch' });
    expect(onError).toHaveBeenCalled();
  });
});

describe('relaunchForUpdate linux option', () => {
  const refused = { invoke: async () => { throw new Error('no helper'); } };

  it('runs the plugin relaunch on linux and rethrows elsewhere', async () => {
    const relaunch = vi.fn();
    await relaunchForUpdate(refused, { linux: { platform: () => 'linux', relaunch } });
    expect(relaunch).toHaveBeenCalledOnce();
    await expect(relaunchForUpdate(refused, { linux: { platform: () => 'macos', relaunch } })).rejects.toThrow('no helper');
    expect(relaunch).toHaveBeenCalledOnce();
  });
});
