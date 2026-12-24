import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import { RIGHTKIT_CRASH_WINDOW_ERROR_COMMAND, installWindowCrashCapture, scrubWindowCrashText } from './crash.js';
import type { WindowCrashPayload, WindowCrashTarget } from './crash.js';
import type { LogsInvoke } from './index.js';

// A recording stand-in for the native command bridge: it keeps every call it receives.
function recordingInvoke(fail = false) {
  const calls: Array<[string, { report: WindowCrashPayload }]> = [];
  const invoke: LogsInvoke = async <T>(command: string, args?: Record<string, unknown>) => {
    calls.push([command, args as { report: WindowCrashPayload }]);
    if (fail) throw new Error('boom');
    return undefined as T;
  };
  return { invoke, calls, reports: () => calls.map(([, args]) => args.report) };
}

// An event target that remembers one listener per event type, as the window does for these two events.
function fakeTarget() {
  const handlers = new Map<string, (event: unknown) => void>();
  const target: WindowCrashTarget = {
    addEventListener: (type, listener) => void handlers.set(type, listener),
    removeEventListener: (type) => void handlers.delete(type),
  };
  return { target, handlers };
}

describe('scrubWindowCrashText', () => {
  it('does not let a comma or bracket cut a URL redaction short', () => {
    assert.equal(
      scrubWindowCrashText('GET https://h.example/o?fields=a,(b)&d=S1 failed'),
      'GET https://h.example/o?[redacted] failed',
    );
  });
});

describe('installWindowCrashCapture', () => {
  it('installs nothing until called and uninstalls cleanly', () => {
    const { target, handlers } = fakeTarget();
    assert.equal(handlers.size, 0);
    const off = installWindowCrashCapture({ invoke: recordingInvoke().invoke, target });
    assert.equal(handlers.size, 2);
    off();
    assert.equal(handlers.size, 0);
  });

  it('scrubs, caps and sends an error event', () => {
    const recorder = recordingInvoke();
    const { target, handlers } = fakeTarget();
    installWindowCrashCapture({ invoke: recorder.invoke, target, redactValues: ['my-db-key'], maxMessageChars: 40 });
    handlers.get('error')!({
      error: new Error('failed my-db-key for bob@example.com ' + 'x'.repeat(200)),
      filename: 'app://localhost/assets/index.js?token=abc',
      lineno: 7,
      colno: 3,
    });
    assert.equal(recorder.calls.length, 1);
    const [command, args] = recorder.calls[0]!;
    assert.equal(command, RIGHTKIT_CRASH_WINDOW_ERROR_COMMAND);
    assert.equal(args.report.kind, 'error');
    assert.ok(args.report.message.length <= 40);
    assert.equal(args.report.message.includes('my-db-key'), false);
    assert.equal(args.report.source, 'index.js:7:3');
  });

  it('records rejections and tolerates non-error reasons', () => {
    const recorder = recordingInvoke();
    const { target, handlers } = fakeTarget();
    installWindowCrashCapture({ invoke: recorder.invoke, target, maxPerWindow: 20 });
    for (const reason of [{ code: 'E_OPEN', message: 'Cannot open' }, 42, false, null, undefined, 12n]) {
      handlers.get('unhandledrejection')!({ reason });
    }
    assert.deepEqual(recorder.reports().map((report) => report.message), ['E_OPEN: Cannot open', '42', 'false', 'null', 'undefined', '12n']);
  });

  it('scrubs a bearer token carried by a rejection', () => {
    const recorder = recordingInvoke();
    const { target, handlers } = fakeTarget();
    installWindowCrashCapture({ invoke: recorder.invoke, target });
    handlers.get('unhandledrejection')!({ reason: 'Bearer abcdefghijkl1234' });
    assert.equal(recorder.reports()[0]!.message.includes('abcdefghijkl1234'), false);
  });

  it('rate limits per window and in total', () => {
    const recorder = recordingInvoke();
    const { target, handlers } = fakeTarget();
    let t = 0;
    installWindowCrashCapture({ invoke: recorder.invoke, target, maxPerWindow: 2, windowMs: 100, maxTotal: 3, now: () => t });
    for (let i = 0; i < 5; i++) handlers.get('error')!({ message: 'm' });
    assert.equal(recorder.calls.length, 2);
    t = 200;
    for (let i = 0; i < 5; i++) handlers.get('error')!({ message: 'm' });
    assert.equal(recorder.calls.length, 3);
  });

  it('never throws when invoke fails', () => {
    const { target, handlers } = fakeTarget();
    installWindowCrashCapture({
      invoke: () => {
        throw new Error('boom');
      },
      target,
    });
    assert.doesNotThrow(() => handlers.get('error')!({ message: 'x' }));
    const second = fakeTarget();
    installWindowCrashCapture({ invoke: recordingInvoke(true).invoke, target: second.target });
    assert.doesNotThrow(() => second.handlers.get('error')!({ message: 'x' }));
  });
});

describe('scrubWindowCrashText', () => {
  it('removes home paths, jwt and long hex', () => {
    const out = scrubWindowCrashText('/Users/bob/x eyJabcdefghi.jklmnopqr.stu ' + 'a'.repeat(40));
    assert.equal(out.includes('bob'), false);
    assert.equal(out.includes('eyJ'), false);
    assert.equal(out.includes('aaaaaaaa'), false);
  });
});
