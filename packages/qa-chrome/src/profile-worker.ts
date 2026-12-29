import { lstatSync, mkdtempSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { sendBrowserClose } from './browser-close.js';
import { killVerifiedProcesses, probeProfileProcesses } from './index.js';
import { removeDirInChild } from './remove-dir.js';

const prefix = process.argv[2];
if (!process.send || !process.connected || !/^[\w. -]{1,96}$/.test(prefix) || prefix === '.' || prefix === '..') {
  throw new Error('An owned Chrome profile requires a controller');
}
const dir = mkdtempSync(path.resolve(tmpdir(), prefix));
const original = lstatSync(dir, { bigint: true });

function stillOwned(): boolean {
  try {
    const now = lstatSync(dir, { bigint: true });
    return now.isDirectory() && now.dev === original.dev && now.ino === original.ino
      && now.birthtimeNs === original.birthtimeNs;
  } catch { return false; }
}

function browserEndpoint(): string | undefined {
  // Chrome writes this in the new directory for --remote-debugging-port=0.
  // This survives controller death even during launch. No URL is logged or saved.
  try {
    const active = path.join(dir, 'DevToolsActivePort');
    const info = lstatSync(active);
    if (!info.isFile() || info.size > 256) return;
    const [port, route] = readFileSync(active, 'utf8').trim().split(/\r?\n/);
    if (/^[1-9]\d{0,4}$/.test(port) && Number(port) <= 65535
      && /^\/devtools\/browser\/[0-9a-f-]{36}$/i.test(route)) return 'ws://127.0.0.1:' + port + route;
  } catch { /* Still starting or already gone. */ }
}

async function recover(): Promise<void> {
  const start = performance.now();
  let empty = false;
  while (performance.now() - start < 45_000 && stillOwned()) {
    const rows = probeProfileProcesses(dir, 3_000);
    if (rows?.length === 0 && empty) {
      if (!stillOwned()) return;
      try {
        await removeDirInChild(dir, 4_000, AbortSignal.timeout(4_000));
        return;
      } catch {
        // A locked handle may still be closing. Recheck ownership & liveness.
      }
    }
    empty = rows?.length === 0;
    if (rows?.length && stillOwned()) {
      const endpoint = browserEndpoint();
      if (endpoint) await sendBrowserClose(endpoint, 1500);
      if (process.platform === 'win32' && performance.now() - start > 8000 && stillOwned()) {
        const live = probeProfileProcesses(dir, 3000);
        if (live?.length) killVerifiedProcesses(live, 3000);
      }
    }
    await delay(250);
  }
  if (stillOwned()) process.exitCode = 1;
}

let released = false;
process.once('message', (message) => {
  if (message !== 'release') return;
  released = true;
  if (process.connected) process.disconnect?.();
});
process.once('disconnect', () => {
  if (!released) void recover().catch(() => { process.exitCode = 1; });
});
process.send(dir, () => { /* Disconnect also handles a failed initial write. */ });
