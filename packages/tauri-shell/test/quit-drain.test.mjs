import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createShell, EVENTS } from '../dist/index.js';

function makeHost(handlers = {}) {
  const calls = [];
  const listeners = new Map();
  const transport = {
    invoke: async (command, args) => {
      calls.push({ command, args });
      if (!Object.hasOwn(handlers, command)) throw new Error(`Command ${command} not found`);
      return handlers[command](args);
    },
    listen: async (event, handler) => {
      if (!listeners.has(event)) listeners.set(event, new Set());
      listeners.get(event).add(handler);
      return () => listeners.get(event).delete(handler);
    },
  };
  const emit = (event, payload) => {
    for (const fn of [...(listeners.get(event) ?? [])]) fn(payload);
  };
  return { transport, calls, emit };
}

test('a throwing onQuitReport after a rejected drain handler still invokes rk_shell_finish_quit', async () => {
  let reporterCalls = 0;
  const host = makeHost({
    rk_shell_capabilities: () => ({ quitDrain: true, notifyBypassDnd: false }),
    rk_shell_finish_quit: () => undefined,
  });
  const shell = createShell(host.transport, {
    onQuitReport: () => {
      reporterCalls += 1;
      throw new Error('reporter exploded');
    },
  });

  await shell.onQuitRequested(async () => {
    throw new Error('handler failed');
  });

  const report = await shell.quit();
  assert.equal(reporterCalls, 1);
  assert.equal(report.outcome, 'drained');
  assert.equal(report.errors.length, 1);
  assert.equal(
    host.calls.filter((c) => c.command === 'rk_shell_finish_quit').length,
    1,
    'rk_shell_finish_quit must still be invoked even when onQuitReport throws',
  );
});

test('a failed quit attempt with a throwing onQuitReport resets quitting so retry succeeds', async () => {
  let finishAttempts = 0;
  let reporterCalls = 0;
  const host = makeHost({
    rk_shell_capabilities: () => ({ quitDrain: true, notifyBypassDnd: false }),
    rk_shell_finish_quit: () => {
      finishAttempts += 1;
      if (finishAttempts === 1) throw new Error('transient finish error');
      return undefined;
    },
  });
  const shell = createShell(host.transport, {
    onQuitReport: () => {
      reporterCalls += 1;
      throw new Error('reporter exploded');
    },
  });

  await shell.onQuitRequested(async () => {
    throw new Error('handler failed');
  });

  // First attempt fails at rk_shell_finish_quit after throwing onQuitReport.
  await assert.rejects(
    shell.quit(),
    (err) => err?.code === 'other' && /transient finish error/.test(err?.message ?? ''),
  );
  assert.equal(finishAttempts, 1);
  assert.equal(reporterCalls, 1);

  // Subsequent quit attempt must retry cleanly instead of reusing a rejected promise.
  const retryReport = await shell.quit();
  assert.equal(finishAttempts, 2);
  assert.equal(reporterCalls, 2);
  assert.equal(retryReport.outcome, 'drained');
  assert.equal(retryReport.errors.length, 1);
});

test('host quit-requested event isolates throwing onQuitReport and allows retry', async () => {
  let finishAttempts = 0;
  const host = makeHost({
    rk_shell_capabilities: () => ({ quitDrain: true, notifyBypassDnd: false }),
    rk_shell_finish_quit: () => {
      finishAttempts += 1;
      if (finishAttempts === 1) throw new Error('host busy');
      return undefined;
    },
  });
  const shell = createShell(host.transport, {
    onQuitReport: () => {
      throw new Error('reporter exploded');
    },
  });

  await shell.onQuitRequested(async () => {
    throw new Error('drain failed');
  });

  host.emit(EVENTS.quitRequested, undefined);
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.equal(finishAttempts, 1);

  // Renderer retry after failed host-initiated quit succeeds.
  const report = await shell.quit();
  assert.equal(finishAttempts, 2);
  assert.equal(report.outcome, 'drained');
});
