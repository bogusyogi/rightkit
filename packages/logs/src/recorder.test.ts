import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import { createDiagnosticsRecorder } from './recorder.js';
import type { DiagnosticInput, DiagnosticsRecorderConfig } from './recorder.js';

// In-memory storage that counts its calls. No browser globals are stubbed: without a window
// the recorder flushes synchronously, so these tests need no timers.
function memoryStorage(initial: Record<string, string> = {}) {
  const data = new Map(Object.entries(initial));
  const calls = { getItem: 0, setItem: 0, removeItem: 0 };
  let failNextWrite = false;
  return {
    data,
    calls,
    failNextWrite: () => {
      failNextWrite = true;
    },
    getItem: (key: string) => {
      calls.getItem += 1;
      return data.get(key) ?? null;
    },
    setItem: (key: string, value: string) => {
      calls.setItem += 1;
      if (failNextWrite) {
        failNextWrite = false;
        throw new Error('quota');
      }
      data.set(key, value);
    },
    removeItem: (key: string) => {
      calls.removeItem += 1;
      data.delete(key);
    },
  };
}

function setup(options: Partial<DiagnosticsRecorderConfig> = {}) {
  const storage = memoryStorage();
  let time = 1000;
  const recorder = createDiagnosticsRecorder({
    storageKey: 'test.diagnostics',
    allowedEvents: ['open', 'close'],
    storage,
    now: () => time,
    ...options,
  });
  return { recorder, storage, at: (value: number) => (time = value) };
}

describe('diagnostics recorder', () => {
  it('evicts oldest entries, returns copies, deduplicates consecutive kind+event below 1000 ms', () => {
    const { recorder, at } = setup();
    assert.equal(recorder.record({ kind: 'perf', event: 'open', duration_ms: 1 }), true);
    at(1999);
    assert.equal(recorder.record({ kind: 'perf', event: 'open', duration_ms: 2 }), false);
    at(2000);
    assert.equal(recorder.record({ kind: 'perf', event: 'open', duration_ms: 2 }), true);
    assert.equal(recorder.record({ kind: 'event', event: 'open' }), true);
    for (let i = 0; i < 85; i += 1) {
      at(3000 + i * 1000);
      recorder.record({ kind: 'event', event: i % 2 ? 'open' : 'close' });
    }
    const copy = recorder.snapshot();
    assert.equal(copy.length, 80);
    assert.equal(copy[0]!.ts_ms, 8000);
    copy[0]!.event = 'open';
    copy.pop();
    assert.equal(recorder.snapshot().length, 80);
    recorder.dispose();
  });

  it('accepts backward clock movement & deduplicates relative to newly accepted timestamp', () => {
    const { recorder, at } = setup();
    assert.equal(recorder.record({ kind: 'event', event: 'open' }), true);
    at(500);
    assert.equal(recorder.record({ kind: 'event', event: 'open' }), true);
    at(1200);
    assert.equal(recorder.record({ kind: 'event', event: 'open' }), false);
    recorder.dispose();
  });

  it('rejects invalid input before storage & projects only fixed allowed fields', () => {
    const { recorder, storage } = setup();
    const invalid: unknown[] = [
      null,
      {},
      { kind: 'error', event: 'unknown' },
      { kind: 'event', event: ' open' },
      { kind: 'event', event: 'open\n' },
      { kind: 'other', event: 'open' },
      { kind: 'event', event: 'open', duration_ms: 2 },
      { kind: 'perf', event: 'open', duration_ms: -1 },
      { kind: 'perf', event: 'open', duration_ms: 0.5 },
      { kind: 'perf', event: 'open', duration_ms: Infinity },
      { kind: 'perf', event: 'open', duration_ms: Number.MAX_SAFE_INTEGER + 1 },
      {
        get kind() {
          throw new Error('private');
        },
        event: 'open',
      },
    ];
    for (const input of invalid) assert.equal(recorder.record(input as DiagnosticInput), false);
    assert.equal(storage.calls.getItem, 0);
    assert.equal(storage.calls.setItem, 0);
    recorder.record({
      kind: 'perf',
      event: 'open',
      duration_ms: 0,
      detail: 'private',
      content: 'private',
      source: '/private',
      stack: 'private',
      message: 'private',
    } as DiagnosticInput);
    assert.deepEqual(recorder.snapshot(), [{ schema_version: 1, ts_ms: 1000, kind: 'perf', event: 'open', duration_ms: 0 }]);
    assert.equal(recorder.text().includes('private'), false);
    assert.equal(storage.data.get('test.diagnostics')?.includes('private'), false);
    recorder.dispose();
  });

  it('validates config with a TypeError & copies allowlists', () => {
    const base = { storageKey: 'key', allowedEvents: ['open'] };
    const bad: Array<Partial<DiagnosticsRecorderConfig>> = [
      { storageKey: '' },
      { allowedEvents: ['private text'] },
      { allowedEvents: ['open\n'] },
      { allowedEvents: ['x'.repeat(97)] },
      { legacyKeys: ['key'] },
      { enabled: 'private' as unknown as boolean },
      { now: 1 as unknown as () => number },
      { storage: {} as DiagnosticsRecorderConfig['storage'] },
    ];
    for (const extra of bad) {
      assert.throws(() => createDiagnosticsRecorder({ ...base, ...extra } as DiagnosticsRecorderConfig), TypeError);
    }
    const allowedEvents = ['open'];
    const { recorder } = setup({ allowedEvents });
    allowedEvents.push('close');
    assert.equal(recorder.record({ kind: 'event', event: 'close' }), false);
    recorder.dispose();
  });

  it('restores only projected valid schema entries, capped to last 80', () => {
    const entries = Array.from({ length: 90 }, (_, i) => ({
      schema_version: 1,
      ts_ms: i,
      kind: 'perf',
      event: 'open',
      duration_ms: i,
      detail: 'private',
    }));
    const storage = memoryStorage({
      key: JSON.stringify({
        schema_version: 1,
        entries: [
          { schema_version: 1, ts_ms: -1, kind: 'event', event: 'open' },
          { schema_version: 2, ts_ms: 0, kind: 'event', event: 'open' },
          ...entries,
          { schema_version: 1, ts_ms: 0, kind: 'event', event: 'unknown' },
          { schema_version: 1, ts_ms: 0, kind: 'perf', event: 'open', duration_ms: NaN },
        ],
      }),
    });
    const { recorder } = setup({ storageKey: 'key', storage });
    assert.equal(recorder.snapshot().length, 80);
    assert.equal(recorder.snapshot()[0]!.ts_ms, 10);
    assert.equal(recorder.text().includes('private'), false);
    recorder.flush();
    assert.equal(storage.data.get('key')?.includes('private'), false);
    recorder.dispose();
  });

  it('migrates legacy timestamps & labels only after a successful sanitized write', () => {
    const storage = memoryStorage({
      old: JSON.stringify([
        { t: '2026-01-01T00:00:00.000Z', kind: 'event', msg: 'open', detail: 'private' },
        { t: 'invalid', kind: 'event', msg: 'open' },
        { t: '2026-01-01T00:00:00.000Z', kind: 'error', msg: 'private text' },
      ]),
    });
    const { recorder } = setup({ storageKey: 'key', legacyKeys: ['old'], storage });
    assert.deepEqual(recorder.snapshot(), [
      { schema_version: 1, ts_ms: Date.parse('2026-01-01T00:00:00Z'), kind: 'event', event: 'open' },
    ]);
    storage.failNextWrite();
    assert.equal(recorder.flush(), 'failed');
    assert.equal(storage.calls.removeItem, 0);
    assert.equal(recorder.flush(), 'ok');
    assert.equal(storage.data.has('old'), false);
    assert.equal(storage.data.get('key')?.includes('private'), false);
    recorder.dispose();
  });

  it('never falls back from malformed current data & bounds input bytes before parsing', () => {
    const malformed = memoryStorage({ key: '{not json' });
    const first = setup({ storageKey: 'key', storage: malformed }).recorder;
    assert.deepEqual(first.snapshot(), []);
    first.dispose();

    const oversized = memoryStorage({ key: 'x'.repeat(64 * 1024 + 1) });
    const second = setup({ storageKey: 'key', storage: oversized }).recorder;
    assert.deepEqual(second.snapshot(), []);
    second.dispose();
  });

  it('clear works while disabled and reports a removal result', () => {
    const { recorder, storage } = setup();
    recorder.record({ kind: 'event', event: 'open' });
    recorder.flush();
    recorder.setEnabled(false);
    assert.equal(recorder.clear(), 'ok');
    assert.deepEqual(recorder.snapshot(), []);
    assert.equal(storage.data.has('test.diagnostics'), false);
    recorder.dispose();
  });

  it('dispose makes later operations inert', () => {
    const { recorder } = setup();
    recorder.record({ kind: 'event', event: 'open' });
    assert.equal(recorder.dispose(), 'ok');
    assert.equal(recorder.record({ kind: 'event', event: 'close' }), false);
    assert.deepEqual(recorder.snapshot(), []);
    assert.equal(recorder.dispose(), 'disposed');
  });
});
