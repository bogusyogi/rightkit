// A message runs in the permission mode its chat has at the daemon. These keep that the mode on screen:
// picks are written one at a time per chat, sends wait for them, and views re-read after a change.

const writes = new Map<string, Promise<void>>();
const writeCounts = new Map<string, number>();
const readListeners = new Set<() => void>();
let readVersion = 0;

/** The daemon may have changed a mode: whoever shows one reads it again. */
export function requestPermissionModeRead(): void {
  readVersion += 1;
  for (const listener of readListeners) listener();
}

export function subscribePermissionModeReads(listener: () => void): () => void {
  readListeners.add(listener);
  return () => readListeners.delete(listener);
}

export function permissionModeReadVersion(): number {
  return readVersion;
}

export function trackPermissionModeWrite(sessionId: string, send: () => Promise<unknown>): Promise<void> {
  writeCounts.set(sessionId, (writeCounts.get(sessionId) ?? 0) + 1);
  const before = writes.get(sessionId)?.catch(() => undefined) ?? Promise.resolve();
  const write: Promise<void> = before
    .then(send)
    .then(() => undefined)
    .finally(() => {
      if (writes.get(sessionId) === write) writes.delete(sessionId);
      requestPermissionModeRead();
    });
  writes.set(sessionId, write);
  return write;
}

export function permissionModeWritePending(sessionId: string): boolean {
  return writes.has(sessionId);
}

/** Call before reading a mode; the answer says whether no pick has made that read old. */
export function watchPermissionModeWrites(sessionId: string): () => boolean {
  const count = writeCounts.get(sessionId);
  const pending = writes.has(sessionId);
  return () => !pending && writeCounts.get(sessionId) === count;
}

/** Waits for the picks on their way. Rejects when the last one failed, so nothing is sent. */
export async function permissionModeSettled(sessionId: string): Promise<void> {
  for (let write = writes.get(sessionId); write; write = writes.get(sessionId)) {
    try {
      await write;
    } catch {
      throw new Error("The permission mode was not changed, so nothing was sent.");
    }
  }
}
