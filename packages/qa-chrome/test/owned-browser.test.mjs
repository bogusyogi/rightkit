import assert from 'node:assert/strict';
import { fork } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, mkdtempSync, rmSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import {
  closeChromeGracefully, launchChromeForTesting, probeProfileProcesses,
  requireChromeClosed, PINNED_CHROME_FOR_TESTING, codeSignCloneEntries, CHROME_FOR_TESTING_ENV,
} from '../dist/index.js';
import { testChromePath } from './assets.mjs';

const executablePath = testChromePath();
const args = ['--disable-background-networking', '--disable-component-update'];
const real = (name, fn) => test(name, { timeout: 180_000 }, async () => {
  assert.ok(executablePath, 'Pinned Chrome is required. Run pnpm test:assets or set RIGHTKIT_CHROME_FOR_TESTING.');
  const before = process.listenerCount('exit');
  const clones = new Set(codeSignCloneEntries());
  await fn();
  assert.equal(process.listenerCount('exit'), before, 'host registration remained');
  assert.deepEqual(codeSignCloneEntries().filter((entry) => !clones.has(entry)), []);
});

async function useBrowser(options, body) {
  const browser = await launchChromeForTesting({ executablePath, args, ...options });
  try {
    const response = await fetch('http://127.0.0.1:' + browser.port + '/json/version',
      { signal: AbortSignal.timeout(10_000) });
    assert.equal((await response.json()).Browser.split('/').at(-1), PINNED_CHROME_FOR_TESTING.version);
    await body(browser);
  } finally {
    const report = await browser.close();
    requireChromeClosed(report);
    assert.equal(await browser.close(), report);
    assert.deepEqual(probeProfileProcesses(browser.profileDir), []);
    assert.equal(existsSync(browser.profileDir), Boolean(options.userDataDir));
  }
}

real('success, failed assertion & caller profile all preserve ownership', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'rk-caller-'));
  const sentinel = join(dir, 'sentinel');
  try {
    writeFileSync(sentinel, 'keep');
    await useBrowser({ userDataDir: dir }, async () => {});
    assert.equal(readFileSync(sentinel, 'utf8'), 'keep');
    await assert.rejects(useBrowser({}, async () => assert.fail('intentional test failure')),
      { code: 'ERR_ASSERTION', message: 'intentional test failure' });
  } finally {
    if (probeProfileProcesses(dir)?.length === 0) rmSync(dir, { recursive: true, force: true });
  }
});

real('hung close is bounded & unknown cleanup cannot pass', async () => {
  const server = createServer(() => {});
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  try {
    await useBrowser({}, async (browser) => {
      const started = performance.now();
      const report = await closeChromeGracefully({
        child: browser.process, profileDir: browser.profileDir, budgetMs: 150,
        wsEndpoint: 'ws://127.0.0.1:' + server.address().port + '/unanswered',
        profileRemoveMs: 0,
      });
      assert.ok(performance.now() - started < 3000, 'unbounded close');
      assert.throws(() => requireChromeClosed(report), /incomplete/);
    });
  } finally {
    const done = once(server, 'close');
    server.close();
    server.closeAllConnections();
    await done;
  }
  assert.equal(server.listening, false);
});

for (const mode of ['exit', 'kill']) {
  real('controller ' + mode + ' reaps only its own temporary browser', async () => {
    await useBrowser({}, async (other) => {
      const controller = fork(new URL('./controller.mjs', import.meta.url), [mode],
        { windowsHide: true, stdio: ['ignore', 'ignore', 'ignore', 'ipc'], execArgv: [],
          env: { ...process.env, [CHROME_FOR_TESTING_ENV]: executablePath } });
      const exited = once(controller, 'exit');
      try {
        const data = await Promise.race([
          once(controller, 'message', { signal: AbortSignal.timeout(45_000) }).then(([value]) => value),
          exited.then(() => undefined),
        ]);
        assert.ok(data?.dir?.startsWith(join(tmpdir(), 'rk-lost-controller-')));
        if (mode === 'kill') assert.equal(controller.kill('SIGKILL'), true);
        const [code] = await exited;
        if (mode === 'exit') assert.equal(code, 0);
        const until = performance.now() + 60_000;
        while (existsSync(data.dir) && performance.now() < until) await delay(250);
        assert.equal(existsSync(data.dir), false, 'temporary profile survived');
        assert.deepEqual(probeProfileProcesses(data.dir), []);
        const status = await fetch('http://127.0.0.1:' + other.port + '/json/version',
          { signal: AbortSignal.timeout(10_000) });
        assert.equal(status.ok, true);
        assert.equal((await status.json()).webSocketDebuggerUrl === other.wsEndpoint, true);
        assert.ok(probeProfileProcesses(other.profileDir)?.length);
      } finally {
        if (controller.exitCode === null && controller.signalCode === null) controller.kill();
      }
    });
  });
}
