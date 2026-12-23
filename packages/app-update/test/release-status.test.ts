import { describe, expect, it, vi } from 'vitest';
import { fetchReleaseStatus } from '../src/index.js';

const jsonResponse = (body: unknown) => new Response(JSON.stringify(body), {
  status: 200,
  headers: { 'content-type': 'application/json' },
});

describe('fetchReleaseStatus', () => {
  it('accepts the public version-only status response', async () => {
    const body = {
      schema: 1,
      appKey: 'example-app',
      platform: 'windows',
      patchVersion: '1.4.2',
      updateVersion: '2.0.0',
    };
    const fetchImpl = vi.fn(async () => jsonResponse(body));

    await expect(fetchReleaseStatus('https://status.example.com/v1/apps/example-app/releases/status.json', fetchImpl)).resolves.toEqual(body);
    expect(fetchImpl).toHaveBeenCalledWith('https://status.example.com/v1/apps/example-app/releases/status.json', { cache: 'no-store' });
  });

  it('rejects status responses containing private artifact coordinates', async () => {
    const fetchImpl = vi.fn(async () => jsonResponse({
      schema: 1,
      appKey: 'example-app',
      platform: 'windows',
      patchVersion: null,
      updateVersion: '2.0.0',
      url: 'https://private.example/update',
    }));

    await expect(fetchReleaseStatus('https://status.example.com/status.json', fetchImpl)).rejects.toThrow('release status');
  });

  it('rejects a failed HTTP status without reading the body', async () => {
    const fetchImpl = vi.fn(async () => new Response('nope', { status: 503 }));
    await expect(fetchReleaseStatus('https://status.example.com/status.json', fetchImpl)).rejects.toThrow('(503)');
  });
});
