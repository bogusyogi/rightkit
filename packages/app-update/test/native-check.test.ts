import { describe, expect, it, vi } from 'vitest';
import { createNativeUpdateCheck, type NativeUpdateInfo, type UpdateDownloadEvent } from '../src/index.js';

function host(info: NativeUpdateInfo | null) {
  const invoke = vi.fn(async (command: string, args?: Record<string, unknown>) => {
    if (command === 'check') return info;
    const send = args?.onEvent as (event: UpdateDownloadEvent) => void;
    send({ event: 'Started', data: { contentLength: 10 } });
    send({ event: 'Finished' });
    return undefined;
  });
  const check = createNativeUpdateCheck({
    invoke: invoke as <T>(command: string, args?: Record<string, unknown>) => Promise<T>,
    createChannel: (onEvent) => onEvent,
    checkCommand: 'check',
    installCommand: 'install',
  });
  return { check, invoke };
}

describe('native update check', () => {
  it('answers null when there is no update', async () => {
    const { check } = host(null);
    expect(await check()).toBeNull();
  });

  it('hands the webview no check id, presents it on install and forwards download events', async () => {
    const { check, invoke } = host({ version: '1.2.3', rawJson: { tier: 'update' }, checkId: 'check-1' });
    const update = await check();
    expect(update).toMatchObject({ version: '1.2.3', rawJson: { tier: 'update' } });
    expect(Object.keys(update!).sort()).toEqual(['downloadAndInstall', 'rawJson', 'version']);

    const events: string[] = [];
    await update!.downloadAndInstall((event) => events.push(event.event));
    expect(events).toEqual(['Started', 'Finished']);
    expect(invoke).toHaveBeenLastCalledWith('install', expect.objectContaining({ checkId: 'check-1' }));
  });

  it('installs without an event callback', async () => {
    const { check } = host({ version: '1.0.0', checkId: 'check-2' });
    const update = await check();
    await expect(update!.downloadAndInstall()).resolves.toBeUndefined();
  });
});
