import { fork } from 'node:child_process';
import { tmpdir } from 'node:os';
import path from 'node:path';

export interface ProfileGuard {
  dir: string;
  release(): void;
  recover(): void;
}

// Only the worker creates a disposable directory. There is deliberately no API for
// a harness to nominate a path for deletion. A caller-owned profile has no guard.
export function guardProfile(prefix: string): Promise<ProfileGuard> {
  if (!/^[\w. -]{1,96}$/.test(prefix) || prefix === '.' || prefix === '..') {
    throw new Error('Chrome profile prefix must be a short filename');
  }
  const worker = fork(new URL('./profile-worker.js', import.meta.url), [prefix], {
    detached: true, windowsHide: true, execArgv: [], stdio: ['ignore', 'ignore', 'ignore', 'ipc'],
  });
  return new Promise((resolve, reject) => {
    let ready = false;
    let lost = false;
    const failed = () => {
      lost = true;
      clearTimeout(timer);
      if (worker.connected) worker.disconnect();
      if (!ready) reject(new Error('Chrome profile guard unavailable'));
    };
    const timer = setTimeout(failed, 10_000);
    worker.once('error', failed);
    worker.once('exit', failed);
    worker.once('disconnect', failed);
    worker.once('message', (dir: unknown) => {
      if (lost || typeof dir !== 'string' || path.dirname(dir) !== path.resolve(tmpdir())
        || !path.basename(dir).startsWith(prefix)) return failed();
      clearTimeout(timer);
      ready = true;
      worker.unref();
      worker.channel?.unref();
      resolve({
        dir,
        recover() { if (worker.connected) worker.disconnect(); },
        release() {
          if (lost || !worker.connected) throw new Error('Chrome cleanup guard exited early');
          // IPC is ordered. Explicit close owns the outcome, including an incomplete
          // close the caller intends to inspect & retry. EOF without release is loss.
          worker.send('release', () => { if (worker.connected) worker.disconnect(); });
        },
      });
    });
  });
}
