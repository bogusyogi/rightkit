// Process-tree capture and stop for installed-app acceptance runs, on macOS and Windows. A tree is
// captured while its root is alive and remembered by identity (PID plus, on Windows, the creation
// date; on both, the command line), so a reused PID is never mistaken for a process the run started.
// Stop asks the engine to shut down, escalates TERM then KILL on its process group (taskkill /T /F on
// Windows), and then confirms that no captured identity is still alive. Self-contained: no imports
// from this package, so the pure parts run under `node --test` against the TypeScript source.
import { execFile, execFileSync } from 'node:child_process';
import type { ChildProcess } from 'node:child_process';

export interface ProcessRow {
  pid: number;
  parentPid: number;
  pgid: number;
  creationDate: string;
  command: string;
}

/** Identities captured for one run, keyed by PID. */
export type KnownTree = Map<number, ProcessRow>;

export type Rows = ProcessRow[];

/** One row per live process. Windows reads CreationDate and CommandLine; POSIX reads `ps`. */
export function processTable(platform: NodeJS.Platform = process.platform): Rows {
  if (platform === 'win32') {
    const script = "$ErrorActionPreference='Stop'; Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,CreationDate,CommandLine | ConvertTo-Json -Compress";
    const raw = execFileSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', script], {
      encoding: 'utf8', timeout: 10_000, stdio: ['ignore', 'pipe', 'ignore'], windowsHide: true,
    }).trim();
    const parsed = raw ? JSON.parse(raw) : [];
    const list: Array<Record<string, unknown>> = Array.isArray(parsed) ? parsed : [parsed];
    return list.map((row) => ({
      pid: Number(row.ProcessId),
      parentPid: Number(row.ParentProcessId),
      pgid: Number(row.ProcessId),
      creationDate: String(row.CreationDate || ''),
      command: String(row.CommandLine || ''),
    })).filter((row) => row.pid > 0 && row.creationDate);
  }
  const raw = execFileSync('ps', ['-axo', 'pid=,ppid=,pgid=,command='], { encoding: 'utf8', timeout: 10_000 });
  return raw.split('\n').map((line) => line.trim()).filter(Boolean).flatMap((line) => {
    const match = line.match(/^(\d+)\s+(\d+)\s+(\d+)\s+(.*)$/);
    return match ? [{ pid: Number(match[1]), parentPid: Number(match[2]), pgid: Number(match[3]), creationDate: '', command: match[4] }] : [];
  });
}

/**
 * Adds the descendants of `rootPids` found in `rows` to `known`. A row whose PID is already known with
 * a different creation date is a reused PID and is skipped. The roots themselves are not added.
 */
export function extendTree(rows: Rows, rootPids: number[], known: KnownTree): void {
  const queue = [...rootPids];
  const visited = new Set<number>();
  while (queue.length) {
    const parentPid = queue.shift() as number;
    if (visited.has(parentPid)) continue;
    visited.add(parentPid);
    for (const row of rows) {
      if (row.parentPid !== parentPid || visited.has(row.pid)) continue;
      const prior = known.get(row.pid);
      if (prior && prior.creationDate && row.creationDate && prior.creationDate !== row.creationDate) continue;
      known.set(row.pid, row);
      queue.push(row.pid);
    }
  }
}

/**
 * Windows engine capture: records the root's identity, refusing a PID that now belongs to another
 * process, then extends the tree from it. A root that has already exited still extends from its PID.
 */
export function captureRootTree(rows: Rows, rootPid: number, known: KnownTree): void {
  const root = rows.find((row) => row.pid === rootPid);
  const prior = known.get(rootPid);
  if (root && prior && root.creationDate !== prior.creationDate) throw new Error('Windows engine PID was reused');
  if (root) known.set(root.pid, root);
  extendTree(rows, [rootPid], known);
}

/**
 * Browser capture: anchors are browser processes whose command line names one of the run's
 * directories or a marker; their descendants join the tree.
 */
export function captureBrowserTree(
  known: KnownTree,
  rows: Rows,
  anchors: { dirs: string[]; markers: string[] },
): void {
  const found = rows.filter((row) => /chrom|msedge/i.test(row.command)
    && (anchors.dirs.some((dir) => row.command.includes(dir)) || anchors.markers.some((marker) => row.command.includes(marker))));
  for (const row of found) known.set(row.pid, row);
  // A row whose command line could not be read is never taken for a browser child, so it is never stopped.
  extendTree(rows.filter((row) => row.command), found.map((row) => row.pid), known);
}

/** True while any captured identity is still present with the same creation date and command. */
export function treeAlive(known: KnownTree, rows: Rows): boolean {
  if (!known.size) return false;
  const byPid = new Map(rows.map((row) => [row.pid, row]));
  return [...known.values()].some((prior) => {
    const current = byPid.get(prior.pid);
    return current !== undefined
      && current.command === prior.command
      && (!prior.creationDate || current.creationDate === prior.creationDate);
  });
}

/** Descendants of `rootPid` for which `match` returns a value, e.g. a bundled tool running under the engine. */
export function descendantsMatching<T>(
  rootPid: number,
  rows: Rows,
  match: (row: ProcessRow) => T | null,
): Array<T & { pid: number }> {
  const kids = new Set<number>([rootPid]);
  for (let grew = true; grew;) {
    grew = false;
    for (const row of rows) {
      if (!kids.has(row.pid) && kids.has(row.parentPid)) { kids.add(row.pid); grew = true; }
    }
  }
  const found: Array<T & { pid: number }> = [];
  for (const row of rows) {
    if (row.pid === rootPid || !kids.has(row.pid)) continue;
    const value = match(row);
    if (value !== null) found.push({ ...value, pid: row.pid });
  }
  return found;
}

function signalRow(row: ProcessRow): void {
  if (process.platform === 'win32') {
    try { execFileSync('taskkill.exe', ['/PID', String(row.pid), '/T', '/F'], { timeout: 10_000, stdio: 'ignore' }); }
    catch (error) {
      const failure = error as NodeJS.ErrnoException & { status?: number | null };
      if (failure.status !== 128 && failure.code !== 'ESRCH') throw error;
    }
    return;
  }
  try { process.kill(row.pid, 'SIGTERM'); } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== 'ESRCH') throw error;
  }
}

const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * Stops every captured browser process, highest PID first, signals again if any survive after one
 * second, and reports whether the tree is confirmed gone after a second wait. `readRows` returning
 * null (the table could not be read) counts as still alive.
 */
export async function stopKnownTree(known: KnownTree, readRows: () => Rows | null): Promise<boolean> {
  const alive = () => {
    const rows = readRows();
    return rows === null ? true : treeAlive(known, rows);
  };
  const targets = [...known.values()].sort((a, b) => b.pid - a.pid);
  for (const row of targets) signalRow(row);
  for (let deadline = Date.now() + 1_000; alive() && Date.now() < deadline;) await pause(50);
  if (alive()) for (const row of targets) signalRow(row);
  for (let deadline = Date.now() + 1_000; alive() && Date.now() < deadline;) await pause(50);
  return !alive();
}

/** A child process this run started, with the hooks needed to stop it and its tree. */
export interface OwnedTree {
  child: ChildProcess;
  /** Engine identities captured on Windows (on POSIX the process group is the tree). */
  known?: KnownTree;
  /** Browser identities captured for this run. */
  browserKnown?: KnownTree;
  /** Asks the engine to exit over its own protocol. Its error is kept, not thrown. */
  shutdown?: () => Promise<void>;
  shutdownError?: string;
}

export interface OwnedTreeStop {
  reason: string;
  requested: boolean;
  pid: number | undefined;
  exit_code: number | null;
  signal: NodeJS.Signals | null;
  cleaned: boolean;
  tree_confirmed_gone: boolean;
  browser_processes: ProcessRow[];
  browser_tree_confirmed_gone: boolean;
}

function waitChild(child: ChildProcess, timeoutMs: number): Promise<boolean> {
  if (child.exitCode !== null || child.signalCode !== null) return Promise.resolve(true);
  return Promise.race([
    new Promise<boolean>((resolve) => child.once('close', () => resolve(true))),
    new Promise<boolean>((resolve) => setTimeout(() => resolve(false), timeoutMs)),
  ]);
}

/** TERM or KILL the engine's tree: the POSIX process group, or `taskkill /T /F` on Windows. */
function killTree(child: ChildProcess, signal: NodeJS.Signals): Promise<void> {
  if (!child.pid) return Promise.resolve();
  if (process.platform !== 'win32') {
    try { process.kill(-child.pid, signal); } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'ESRCH') throw error;
    }
    return Promise.resolve();
  }
  return new Promise((resolve, reject) => {
    execFile('taskkill', ['/PID', String(child.pid), '/T', '/F'], { windowsHide: true }, (error) => {
      // taskkill exits 128 when the process is already gone, which is the outcome a stop wants.
      const code = (error as { code?: unknown } | null)?.code;
      if (error && code !== 128) return reject(error);
      resolve();
    });
  });
}

function engineTreeAlive(entry: OwnedTree): boolean {
  if (process.platform === 'win32') {
    let rows: Rows;
    try { rows = processTable(); } catch { return true; }
    if (!entry.known?.size) return rows.some((row) => row.pid === Number(entry.child.pid));
    // Identity is PID and creation date: a command line that can no longer be read is not an exit.
    const live = new Map(rows.map((row) => [row.pid, row.creationDate]));
    return [...entry.known.values()].some((prior) => live.get(prior.pid) === prior.creationDate);
  }
  try { process.kill(-(entry.child.pid as number), 0); return true; } catch (error) {
    return (error as NodeJS.ErrnoException).code !== 'ESRCH';
  }
}

async function engineTreeGone(entry: OwnedTree, timeoutMs = 1_000): Promise<boolean> {
  for (let deadline = Date.now() + timeoutMs; Date.now() < deadline;) {
    if (!engineTreeAlive(entry)) return true;
    await pause(50);
  }
  return !engineTreeAlive(entry);
}

/**
 * Stops an owned engine and its tree, then its browser processes. Order: shutdown request, wait,
 * TERM, wait, KILL, wait; then confirm the engine tree and the browser tree are gone. The stop
 * record reports each step so the caller can fail a run that leaves anything behind.
 */
export async function stopOwnedTree(
  entry: OwnedTree,
  options: { reason: string; browserDirs: string[]; browserMarkers: string[] },
): Promise<OwnedTreeStop> {
  const { child } = entry;
  if (process.platform === 'win32') {
    entry.known ??= new Map();
    captureRootTree(processTable(), Number(child.pid), entry.known);
  }
  let requested = false;
  try {
    if (entry.shutdown && child.exitCode === null) {
      await entry.shutdown();
      requested = true;
    }
  } catch (error) {
    entry.shutdownError = String(error);
  }
  if (child.exitCode === null) {
    await waitChild(child, 1_000);
    if (child.exitCode === null) { await killTree(child, 'SIGTERM'); await waitChild(child, 500); }
  }
  if (child.exitCode === null) { await killTree(child, 'SIGKILL'); await waitChild(child, 1_000); }
  const treeConfirmedGone = await engineTreeGone(entry);
  const browserKnown = entry.browserKnown ?? new Map<number, ProcessRow>();
  entry.browserKnown = browserKnown;
  const readRows = (): Rows | null => { try { return processTable(); } catch { return null; } };
  // Not `readRows`: a stop that cannot see the browsers fails, it never reports them gone.
  captureBrowserTree(browserKnown, processTable(), { dirs: options.browserDirs, markers: options.browserMarkers });
  const browserGone = await stopKnownTree(browserKnown, readRows);
  return {
    reason: options.reason,
    requested,
    pid: child.pid,
    exit_code: child.exitCode,
    signal: child.signalCode,
    cleaned: child.exitCode !== null || child.signalCode !== null,
    tree_confirmed_gone: treeConfirmedGone,
    browser_processes: [...browserKnown.values()],
    browser_tree_confirmed_gone: browserGone,
  };
}
