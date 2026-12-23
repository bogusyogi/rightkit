import { describe, expect, it, vi } from 'vitest';
import { createAutoUpdateClient, type AutoUpdateClientConfig, type RuntimeUpdate, type UpdateInstallOptions } from '../src/index.js';

// Manifest-check auth must never reach the artifact origin unless the app asks for it explicitly.
describe('artifact headers never inherit manifest-check auth by default', () => {
  for (const prepared of [false, true]) {
    const adapter = prepared ? 'prepared' : 'combined';

    async function run(extra: Partial<AutoUpdateClientConfig>) {
      let retainedHeaders: Record<string, string> = {};
      let artifactHeaders: Record<string, string> | undefined;
      const download = vi.fn(async (_event?: unknown, options?: UpdateInstallOptions) => {
        // Tauri 2.10.1 clones Update with check headers; only Some(headers) replaces them.
        artifactHeaders = { ...(options?.headers ?? retainedHeaders) };
      });
      const update: RuntimeUpdate = {
        version: '1.2.3',
        rawJson: { tier: 'patch' },
        downloadAndInstall: download,
        ...(prepared ? { download, install: vi.fn(async () => {}) } : {}),
      };
      const client = createAutoUpdateClient({
        check: async (options) => {
          retainedHeaders = { ...options?.headers };
          return update;
        },
        getHeaders: () => ({ Authorization: 'Bearer manifest' }),
        ...extra,
      });
      await client.checkOnce();
      if (prepared) await client.downloadAvailable();
      await client.installAvailable();
      expect(download).toHaveBeenCalledTimes(1);
      return artifactHeaders;
    }

    it(`${adapter}: explicit false preserves deprecated manifest auth reuse`, async () => {
      expect(await run({ strictInstallHeaders: false })).toEqual({ Authorization: 'Bearer manifest' });
    });

    it(`${adapter}: default clears retained manifest authorization`, async () => {
      expect(await run({})).toEqual({});
    });

    it(`${adapter}: explicit strict clears retained manifest authorization`, async () => {
      expect(await run({ strictInstallHeaders: true })).toEqual({});
    });

    it(`${adapter}: undefined callback result clears retained authorization even in legacy mode`, async () => {
      expect(await run({ strictInstallHeaders: false, getInstallHeaders: () => undefined })).toEqual({});
    });

    it(`${adapter}: strict async undefined callback result clears retained authorization`, async () => {
      expect(await run({ strictInstallHeaders: true, getInstallHeaders: async () => undefined })).toEqual({});
    });

    it(`${adapter}: explicit artifact callback replaces retained headers`, async () => {
      expect(await run({ getInstallHeaders: () => ({ X: '1' }) })).toEqual({ X: '1' });
    });
  }
});

describe('install headers for public artifacts', () => {
  it('isolates check headers from install by default when no install-header callback is configured', async () => {
    let installOptions: unknown;
    const client = createAutoUpdateClient({
      check: async () => ({
        version: '1.2.3',
        rawJson: { tier: 'patch' },
        async downloadAndInstall(_onEvent, options) {
          installOptions = options;
        },
      }),
      getHeaders: () => ({ Authorization: 'Bearer activation-token' }),
    });

    await client.checkOnce();
    await client.installAvailable();
    expect(installOptions).toEqual({ headers: {} });
  });

  it('allows a public patch to install without artifact headers', async () => {
    let installOptions: unknown = 'not-called';
    const client = createAutoUpdateClient({
      check: async () => ({
        version: '1.2.3',
        rawJson: { tier: 'patch' },
        async downloadAndInstall(_onEvent, options) {
          installOptions = options;
        },
      }),
      getHeaders: () => ({ Authorization: 'Bearer activation-token' }),
      getInstallHeaders: () => undefined,
    });

    await client.checkOnce();
    await client.installAvailable();
    expect(installOptions).toEqual({ headers: {} });
  });
});
