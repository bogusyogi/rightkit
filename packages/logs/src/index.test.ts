import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import {
  RIGHTKIT_LOGS_CLEAR_COMMAND,
  RIGHTKIT_LOGS_COLLECT_COMMAND,
  RIGHTKIT_LOGS_WRITE_COMMAND,
  createLogsClient,
  scrubLogText,
} from './index.js';
import type { LogsInvoke } from './index.js';

type Call = [string, Record<string, unknown> | undefined];

// A recording stand-in for the native command bridge: it keeps every call and answers with `reply`.
function recordingInvoke(reply: (command: string) => unknown = () => undefined) {
  const calls: Call[] = [];
  const invoke: LogsInvoke = async <T>(command: string, args?: Record<string, unknown>) => {
    calls.push([command, args]);
    return reply(command) as T;
  };
  return { invoke, calls };
}

function writtenEvents(calls: Call[]): Array<Record<string, unknown>> {
  return (calls[0]?.[1]?.events ?? []) as Array<Record<string, unknown>>;
}

describe('scrubLogText', () => {
  it('does not let punctuation cut a URL redaction short', () => {
    const cases: Array<[string, string]> = [
      ['GET https://h.example/o?fields=a,b&f=(x)[0]{y}&sig=S1 failed', 'GET https://h.example/o?[redacted] failed'],
      ["url 'https://h.example/p?q=it's&sig=S1' failed", "url 'https://h.example/p?[redacted]' failed"],
      ["https://h.example/p#it's,S1", 'https://h.example/p'],
      ["https://u:pa,s(s)'S1@h.example/a failed", 'https://h.example/a failed'],
      ['https://h.example/w_1,h_2/a_(b).png?sig=S1', 'https://h.example/w_1,h_2/a_(b).png?[redacted]'],
      ['(see https://h.example/p?sig=a,S1), then', '(see https://h.example/p?[redacted]), then'],
      ['https://a.example,https://u:pw@b.example/?sig=S1', 'https://a.example,https://b.example/?[redacted]'],
      ['see [https://[::1]/?t=S1] done', 'see [https://[::1]/?[redacted]] done'],
    ];
    for (const [input, expected] of cases) assert.equal(scrubLogText(input), expected);
  });
});

describe('scrubLogText signed and escaped URLs', () => {
  it('redacts signed query values on a bare path', () => {
    const out = scrubLogText('url: /o?X-Amz-Credential=AKID%2F1&X-Amz-Signature=ab,S1&x=1 (GET /p?sig=S2).');
    assert.equal(out, 'url: /o?X-Amz-Credential=[redacted]&X-Amz-Signature=[redacted]&x=1 (GET /p?sig=[redacted]).');
    assert.equal(scrubLogText(out), out);
  });

  it('redacts a URL whose slashes are escaped', () => {
    assert.equal(
      scrubLogText(String.raw`GET https:\/\/u:pw@h.example\/o?d=S1 failed`),
      String.raw`GET https:\/\/h.example\/o?[redacted] failed`,
    );
  });
});

describe('createLogsClient', () => {
  it('flushes bounded structured events through the standard local command', async () => {
    const { invoke, calls } = recordingInvoke();
    let now = 100;
    const logs = createLogsClient({
      invoke,
      allowedFields: ['surface', 'count'],
      now: () => now++,
      flushIntervalMs: 0,
    });

    logs.info('app_started', { surface: 'shell', count: 2, transcript: 'private' });
    logs.error('render_failed', { surface: 'preview', unknown: 'drop me' });
    await logs.flush();

    assert.equal(calls.length, 1);
    assert.deepEqual(calls[0], [
      RIGHTKIT_LOGS_WRITE_COMMAND,
      {
        events: [
          { schema_version: 1, ts_ms: 100, level: 'info', event: 'app_started', surface: 'shell', count: 2 },
          { schema_version: 1, ts_ms: 101, level: 'error', event: 'render_failed', surface: 'preview' },
        ],
      },
    ]);
  });

  it('drops the oldest queued item at capacity and emits a content-free marker', async () => {
    const { invoke, calls } = recordingInvoke();
    const logs = createLogsClient({
      invoke,
      allowedFields: [],
      maxBufferedEvents: 2,
      now: () => 42,
      flushIntervalMs: 0,
    });

    logs.info('one');
    logs.info('two');
    logs.info('three');
    await logs.flush();

    const events = writtenEvents(calls);
    assert.deepEqual(events.map((event) => event.event), ['logs_dropped', 'two', 'three']);
    assert.equal(events[0]?.level, 'warn');
    assert.equal(events[0]?.dropped_count, 1);
  });

  it('collects and clears through the shared command contract', async () => {
    const { invoke, calls } = recordingInvoke((command) => (command === RIGHTKIT_LOGS_COLLECT_COMMAND ? { schema_version: 1 } : undefined));
    const logs = createLogsClient({ invoke, allowedFields: [], flushIntervalMs: 0 });

    assert.deepEqual(await logs.collectDiagnostics(), { schema_version: 1 });
    await logs.clear();

    assert.deepEqual(calls, [
      [RIGHTKIT_LOGS_COLLECT_COMMAND, undefined],
      [RIGHTKIT_LOGS_CLEAR_COMMAND, undefined],
    ]);
  });

  it('drops credential-shaped keys but preserves correlation ids, and scrubs strings', async () => {
    const { invoke, calls } = recordingInvoke();
    const logs = createLogsClient({
      invoke,
      allowedFields: ['session_id', 'request_id', 'trace_id', 'credential', 'private_key', 'session_secret', 'detail'],
      flushIntervalMs: 0,
    });
    logs.info('sync', {
      session_id: 'sess-123',
      request_id: 'req-9',
      trace_id: 'tr-1',
      credential: 'cred-value-123',
      private_key: 'pem-value-123',
      session_secret: 'shh-secret-value',
      detail: 'failed for ada@example.com with Bearer abcdefghijklmnop',
    });
    await logs.flush();
    const event = writtenEvents(calls)[0]!;
    assert.equal(event.session_id, 'sess-123');
    assert.equal(event.request_id, 'req-9');
    assert.equal(event.trace_id, 'tr-1');
    assert.equal(event.credential, undefined);
    assert.equal(event.private_key, undefined);
    assert.equal(event.session_secret, undefined);
    assert.equal(event.detail, 'failed for [redacted:email] with Bearer [redacted:credential]');
  });

  it('never propagates local write failures into the app', async () => {
    const logs = createLogsClient({
      invoke: async () => {
        throw new Error('disk unavailable');
      },
      allowedFields: [],
      flushIntervalMs: 0,
    });
    logs.info('app_started');
    assert.equal(await logs.flush(), undefined);
  });
});
