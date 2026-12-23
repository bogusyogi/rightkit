// Generic harness for acceptance runs against an INSTALLED app engine (QA never launches an installed
// app itself; the run drives a copy staged outside the checkout). Everything here is product-neutral:
// the app supplies its names, paths, RPC frames, cases, tool tables and expectations. Process-tree
// capture and stop live in ./process-tree.js. Self-contained apart from node built-ins, so the pure
// parts run under `node --test` against this TypeScript source.
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import type { ChildProcess } from 'node:child_process';
import { createReadStream, chmodSync, constants, copyFileSync, cpSync, existsSync, lstatSync, mkdirSync, readdirSync, readFileSync, readlinkSync, realpathSync, unlinkSync, writeFileSync } from 'node:fs';
import type { Stats } from 'node:fs';
import { createInterface } from 'node:readline';
import https from 'node:https';
import { dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';

// ------------------------------------------------------------------ arguments

export interface ArgSpec {
  /** Flags that take no value, e.g. `--plan`. */
  booleans?: string[];
  /** Options that take one value. Both `--key value` and `--key=value` are accepted. */
  values?: string[];
  /** Options that take one value and may repeat. */
  repeatable?: string[];
  /** Options a caller still accepts and drops, e.g. retired flags. */
  ignored?: string[];
}

export interface ParsedArgs {
  flags: Set<string>;
  values: Record<string, string>;
  lists: Record<string, string[]>;
}

/** Parses argv against a fixed spec. Unknown options, and an option with no value, throw. */
export function parseHarnessArgs(argv: readonly string[], spec: ArgSpec): ParsedArgs {
  const out: ParsedArgs = { flags: new Set(), values: {}, lists: {} };
  const known = new Set([...(spec.values ?? []), ...(spec.repeatable ?? []), ...(spec.ignored ?? [])]);
  const booleans = new Set(spec.booleans ?? []);
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (booleans.has(arg)) { out.flags.add(arg); continue; }
    const split = arg.indexOf('=');
    const key = split < 0 ? arg : arg.slice(0, split);
    if (!known.has(key)) throw new Error(`unknown option ${key}`);
    const value = split < 0 ? argv[++i] : arg.slice(split + 1);
    if (value === undefined || value.startsWith('--')) throw new Error(`${key} needs a value`);
    if ((spec.ignored ?? []).includes(key)) continue;
    const name = key.slice(2);
    if ((spec.repeatable ?? []).includes(key)) (out.lists[name] ??= []).push(value);
    else out.values[name] = value;
  }
  return out;
}

// ------------------------------------------------------------- paths and files

/** True when `candidate` is `root` or inside it. */
export function inside(root: string, candidate: string): boolean {
  const rel = relative(resolve(root), resolve(candidate));
  return rel === '' || (!rel.startsWith(`..${sep}`) && rel !== '..' && !rel.startsWith(sep) && !isAbsolute(rel));
}

/** Resolved, de-duplicated list of paths; empty entries are dropped. */
export function uniqueRoots(paths: Array<string | null | undefined | false>): string[] {
  return [...new Set(paths.filter((path): path is string => Boolean(path)).map((path) => resolve(path)))];
}

export function sha256File(path: string): Promise<string> {
  const stat = lstatSync(path);
  if (!stat.isFile()) return Promise.reject(new Error(`hash requires regular file: ${path}`));
  return new Promise((resolveHash, reject) => {
    const hash = createHash('sha256');
    const stream = createReadStream(path);
    stream.on('data', (chunk) => hash.update(chunk));
    stream.on('error', reject);
    stream.on('end', () => resolveHash(hash.digest('hex')));
  });
}

export interface ArtifactFile { path: string; bytes: number; sha256: string }

export type ArtifactEvidence =
  | { path: string; kind: 'file'; bytes: number; sha256: string }
  | { path: string; kind: 'directory'; files: ArtifactFile[] };

/** Size and SHA-256 of a regular file, or of every file under a directory. Empty files are refused. */
export async function artifactEvidence(path: string, label: string): Promise<ArtifactEvidence> {
  if (!path || !existsSync(path)) throw new Error(`${label}: artifact missing: ${path}`);
  const stat = lstatSync(path);
  if (stat.isFile()) {
    if (stat.size <= 0) throw new Error(`${label}: artifact empty: ${path}`);
    return { path, kind: 'file', bytes: stat.size, sha256: await sha256File(path) };
  }
  if (!stat.isDirectory()) throw new Error(`${label}: artifact is not file/dir: ${path}`);
  const files: ArtifactFile[] = [];
  const visit = async (root: string): Promise<void> => {
    for (const name of readdirSync(root).sort()) {
      const child = join(root, name);
      const childStat = lstatSync(child);
      if (childStat.isDirectory()) await visit(child);
      else if (childStat.isFile()) {
        if (childStat.size <= 0) throw new Error(`${label}: empty artifact file: ${child}`);
        files.push({ path: child, bytes: childStat.size, sha256: await sha256File(child) });
      }
    }
  };
  await visit(path);
  if (files.length === 0) throw new Error(`${label}: artifact directory has no files: ${path}`);
  return { path, kind: 'directory', files };
}

// -------------------------------------------------------------- state guards

/**
 * Recursive snapshot of a private root: sizes and SHA-256 of files, directory and symlink entries,
 * special files by kind. A Windows file another process holds open and that is empty is recorded as
 * `locked` rather than failing the snapshot.
 */
export async function snapshotTree(
  root: string,
  options: { maxEntries?: number; platform?: NodeJS.Platform } = {},
): Promise<Record<string, unknown>> {
  const maxEntries = options.maxEntries ?? 100_000;
  const platform = options.platform ?? process.platform;
  if (!existsSync(root)) return { exists: false };
  const entries: Record<string, unknown> = {};
  const specialEntry = (stat: Stats) => ({
    special: stat.isSocket() ? 'socket'
      : stat.isFIFO() ? 'fifo'
        : stat.isBlockDevice() ? 'block-device'
          : stat.isCharacterDevice() ? 'char-device' : 'other',
    mode: stat.mode,
  });
  const fileEntry = async (path: string, stat: Stats) => {
    try {
      return { bytes: stat.size, sha256: await sha256File(path) };
    } catch (error) {
      if (platform === 'win32' && (error as NodeJS.ErrnoException).code === 'EBUSY' && stat.size === 0) {
        return { bytes: 0, locked: 'EBUSY' };
      }
      throw error;
    }
  };
  let count = 0;
  const visit = async (path: string, rel = ''): Promise<void> => {
    for (const name of readdirSync(path).sort()) {
      if (++count > maxEntries) throw new Error(`state snapshot exceeded entry bound: ${root}`);
      const child = join(path, name);
      const childRel = rel ? join(rel, name) : name;
      const stat = lstatSync(child);
      if (stat.isDirectory()) {
        entries[childRel] = { directory: true };
        await visit(child, childRel);
      } else if (stat.isFile()) entries[childRel] = await fileEntry(child, stat);
      else if (stat.isSymbolicLink()) entries[childRel] = { symlink: readlinkSync(child) };
      else entries[childRel] = specialEntry(stat);
    }
  };
  const rootStat = lstatSync(root);
  if (rootStat.isSymbolicLink()) return { exists: true, symlink: readlinkSync(root) };
  if (rootStat.isFile()) return { exists: true, file: await fileEntry(root, rootStat) };
  if (!rootStat.isDirectory()) return { exists: true, ...specialEntry(rootStat) };
  await visit(root);
  return { exists: true, entries };
}

/** Two guard maps are the same when their snapshots serialise the same. Guard order is fixed by the caller. */
export function snapshotsMatch(before: unknown, after: unknown): boolean {
  return JSON.stringify(before) === JSON.stringify(after);
}

// ------------------------------------------------------------ isolated environment

/**
 * A copy of the environment with every key matching `strip` removed, then `set` applied, then the
 * sandbox hook (which may add OS-root overrides), then `setAfter`. The order is fixed so a sandbox
 * hook sees the run's data directory and the shared directory is set last.
 */
export function isolatedEnv(options: {
  base?: Record<string, string | undefined>;
  strip: RegExp;
  set?: Record<string, string>;
  sandbox?: (env: Record<string, string | undefined>) => void;
  setAfter?: Record<string, string>;
}): Record<string, string | undefined> {
  const env: Record<string, string | undefined> = { ...(options.base ?? process.env) };
  for (const key of Object.keys(env)) if (options.strip.test(key)) delete env[key];
  Object.assign(env, options.set ?? {});
  options.sandbox?.(env);
  Object.assign(env, options.setAfter ?? {});
  return env;
}

// ----------------------------------------------------------- installed delivery

export interface DeliveryResourceExpectation { bytes: number; sha256: string }

export interface DeliveryReceipt {
  engine_path: string;
  app_path: string;
  source_revision: string;
  source_binding: string;
  observed_checkout_revision: string;
  engine_sha256: string;
  app_sha256: string;
  verified_at?: string;
  resources?: Record<string, DeliveryResourceExpectation>;
}

export type ResourceEvidence =
  | { path: string; bytes: number; sha256: string }
  | { path: string; kind: 'directory' };

export interface VerifiedDelivery {
  delivery: DeliveryReceipt;
  engine: string;
  app: string;
  resource: string;
  resourceEvidence: Record<string, ResourceEvidence>;
}

/**
 * Checks a delivery receipt against the installed engine and app: exact source binding, sibling
 * installed bundles outside the checkout, the receipt's engine and app SHA-256, and every resource
 * the receipt lists (size and hash). `resourceDirOf` names where the resources live for the platform.
 * An explicit `engineOverride` must resolve to the receipt's engine.
 */
export async function verifyDelivery(options: {
  receiptPath: string;
  repo: string;
  engineOverride?: string;
  platform?: NodeJS.Platform;
  resourceDirOf: (engine: string) => string;
}): Promise<VerifiedDelivery> {
  const platform = options.platform ?? process.platform;
  const delivery = JSON.parse(readFileSync(options.receiptPath, 'utf8')) as DeliveryReceipt;
  const need = (condition: unknown, message: string): void => { if (!condition) throw new Error(message); };
  need(/^[0-9a-f]{40}$/.test(delivery.source_revision), 'delivery needs exact source_revision');
  need(delivery.source_binding === 'exact', 'delivery source_binding must be exact');
  need(delivery.observed_checkout_revision === delivery.source_revision, 'delivery checkout revision differs');
  need(delivery.engine_path && delivery.app_path, 'delivery needs engine_path & app_path');
  const deliveredEngine = realpathSync(resolve(delivery.engine_path));
  const app = realpathSync(resolve(delivery.app_path));
  const engine = realpathSync(resolve(options.engineOverride || deliveredEngine));
  need(engine === deliveredEngine, '--engine must equal installed delivery engine');
  need(!inside(options.repo, engine), 'installed engine must be outside checkout');
  need(!inside(options.repo, app), 'installed app must be outside checkout');
  need(existsSync(engine) && existsSync(app), 'delivery installed engine/app missing');
  need(resolve(dirname(engine)) === resolve(dirname(app)), 'engine/app are not installed siblings');
  if (platform === 'darwin') {
    need(engine.includes(`${sep}Contents${sep}MacOS${sep}`), 'engine is not in installed Mac bundle');
    need(app.includes(`${sep}Contents${sep}MacOS${sep}`), 'app is not in installed Mac bundle');
  }
  need(await sha256File(engine) === delivery.engine_sha256, 'installed engine hash differs from delivery');
  need(await sha256File(app) === delivery.app_sha256, 'installed app hash differs from delivery');
  const resource = options.resourceDirOf(engine);
  need(existsSync(resource), `installed resource directory missing: ${resource}`);
  return { delivery, engine, app, resource, resourceEvidence: await checkResourceManifest(resource, delivery.resources ?? {}) };
}

/** Each listed resource must exist and match its size and hash. A listed directory only has to exist. */
export async function checkResourceManifest(
  resource: string,
  expected: Record<string, DeliveryResourceExpectation>,
): Promise<Record<string, ResourceEvidence>> {
  const evidence: Record<string, ResourceEvidence> = {};
  for (const [relativePath, want] of Object.entries(expected)) {
    const path = join(resource, relativePath);
    if (!existsSync(path)) throw new Error(`delivery resource missing: ${path}`);
    const stat = lstatSync(path);
    if (stat.isFile()) {
      if (stat.size !== want.bytes) throw new Error(`resource size changed: ${relativePath}`);
      const hash = await sha256File(path);
      if (hash !== want.sha256) throw new Error(`resource hash changed: ${relativePath}`);
      evidence[relativePath] = { path, bytes: stat.size, sha256: want.sha256 };
    } else evidence[relativePath] = { path, kind: 'directory' };
  }
  return evidence;
}

/** Newest receipt under `root` (depth-limited) whose engine and app hashes match. Receipts that do not parse are ignored. */
export function findDeliveryReceipts(options: {
  root: string;
  engineSha256: string;
  appSha256: string;
  maxDepth?: number;
}): Array<{ path: string; source_revision: string; verified_at: string }> {
  const found: Array<{ path: string; source_revision: string; verified_at: string }> = [];
  const maxDepth = options.maxDepth ?? 3;
  const visit = (dir: string, depth: number): void => {
    if (depth > maxDepth || !existsSync(dir)) return;
    for (const name of readdirSync(dir)) {
      const path = join(dir, name);
      let stat;
      try { stat = lstatSync(path); } catch { continue; }
      if (stat.isDirectory()) visit(path, depth + 1);
      else if (stat.isFile() && name === 'delivery.json') {
        try {
          const receipt = JSON.parse(readFileSync(path, 'utf8')) as Partial<DeliveryReceipt>;
          if (receipt.engine_sha256 === options.engineSha256 && receipt.app_sha256 === options.appSha256) {
            found.push({ path, source_revision: String(receipt.source_revision), verified_at: receipt.verified_at || '' });
          }
        } catch { /* unreadable receipts are ignored */ }
      }
    }
  };
  visit(options.root, 0);
  return found.sort((a, b) => b.verified_at.localeCompare(a.verified_at));
}

// ---------------------------------------------------------- staging and tools

export function runTool(command: string, args: string[]): { status: number | null; output: string; error?: Error } {
  const result = spawnSync(command, args, { encoding: 'utf8', timeout: 120_000 });
  return { status: result.status, output: `${result.stdout || ''}${result.stderr || ''}`.trim(), error: result.error };
}

export function hasQuarantine(path: string): boolean {
  return runTool('xattr', ['-p', 'com.apple.quarantine', path]).status === 0;
}

/** Candidate files in `dir`, each named by an upstream file name the table maps to the engine's name. */
export async function readCandidateTools(
  dir: string,
  table: Record<string, string> | undefined,
  label = 'candidate',
): Promise<Array<{ file: string; as: string; path: string; bytes: number; sha256: string }>> {
  if (!table) throw new Error(`${label} is unsupported on this platform (no name table)`);
  if (!existsSync(dir) || !lstatSync(dir).isDirectory()) throw new Error(`${label} is not a directory: ${dir}`);
  const names = readdirSync(dir);
  const unknown = names.filter((name) => !Object.hasOwn(table, name));
  if (unknown.length) throw new Error(`${label} has unrecognised entries: ${unknown.join(', ')}`);
  if (names.length === 0) throw new Error(`${label} has no recognised tool (${Object.keys(table).join(', ')})`);
  return Promise.all(names.sort().map(async (file) => {
    const path = join(dir, file);
    const st = lstatSync(path);
    if (!st.isFile() || st.size <= 0) throw new Error(`${label} ${file} must be a non-empty regular file`);
    return { file, as: table[file], path: realpathSync(path), bytes: st.size, sha256: await sha256File(path) };
  }));
}

export interface StagedApp {
  stageApp: string;
  engine: string;
  resources: string;
  runtime: string;
}

/**
 * Builds `<out>/Stage.app` (macOS only): a copy of the installed runtime directory, a copy of the
 * installed engine (byte-identical, cloned where the filesystem allows), and each candidate tool
 * copied over its engine-expected name. Returns the real paths of the staged bundle.
 */
export function stageAppCopy(options: {
  platform?: NodeJS.Platform;
  out: string;
  installedRuntimeDir: string;
  engineSource: string;
  engineName: string;
  candidates: Array<{ as: string; path: string }>;
}): StagedApp & { candidateStaged: Map<string, string> } {
  if ((options.platform ?? process.platform) !== 'darwin') throw new Error('staged bundle layout is implemented for darwin only');
  const stageApp = join(options.out, 'Stage.app');
  const macos = join(stageApp, 'Contents', 'MacOS');
  const resources = join(stageApp, 'Contents', 'Resources');
  const runtime = join(resources, 'runtime');
  mkdirSync(macos, { recursive: true });
  mkdirSync(resources, { recursive: true });
  cpSync(options.installedRuntimeDir, runtime, { recursive: true, verbatimSymlinks: true, mode: constants.COPYFILE_FICLONE });
  const engine = join(macos, options.engineName);
  copyFileSync(options.engineSource, engine, constants.COPYFILE_FICLONE);
  chmodSync(engine, 0o755);
  const candidateStaged = new Map<string, string>();
  for (const candidate of options.candidates) {
    const target = join(runtime, candidate.as);
    if (existsSync(target)) unlinkSync(target);
    copyFileSync(candidate.path, target, constants.COPYFILE_FICLONE);
    chmodSync(target, 0o755);
    candidateStaged.set(candidate.as, realpathSync(target));
  }
  const real = realpathSync(stageApp);
  return {
    stageApp: real,
    engine: join(real, 'Contents', 'MacOS', options.engineName),
    resources: join(real, 'Contents', 'Resources'),
    runtime: join(real, 'Contents', 'Resources', 'runtime'),
    candidateStaged,
  };
}

/** Staged binary evidence: hash, Gatekeeper quarantine flag, and the first line of `--version` output. */
export function stagedBinaryEvidence(path: string, versionArgs: string[] = ['--version']): {
  path: string; quarantine: boolean; version_ok: boolean; version: string; version_output: string;
} {
  const version = runTool(path, versionArgs);
  return {
    path,
    quarantine: hasQuarantine(path),
    version_ok: version.status === 0,
    version: version.output.split('\n')[0],
    version_output: version.output.slice(0, 300),
  };
}

/** macOS code signature check of one file (`codesign --verify --strict --verbose=2`). */
export function codesignVerify(path: string): { ok: boolean; output: string } {
  const result = runTool('codesign', ['--verify', '--strict', '--verbose=2', path]);
  return { ok: result.status === 0, output: result.output };
}

// ------------------------------------------------------------------ stdin, network

/** Reads one JSON object from stdin, waiting at most `idleMs` for it. Empty or idle stdin yields `value: null`. */
export async function readStdinJson(
  stream: NodeJS.ReadableStream & { isTTY?: boolean; removeAllListeners(event?: string): unknown; pause(): unknown } = process.stdin,
  idleMs = 5000,
): Promise<{ source: string; value: Record<string, unknown> | null }> {
  if (stream.isTTY) return { source: 'defaults:tty', value: null };
  const chunks: Buffer[] = [];
  const result = await new Promise<{ timedOut: boolean }>((done) => {
    const finish = (timedOut: boolean) => {
      clearTimeout(timer);
      stream.removeAllListeners('data'); stream.removeAllListeners('end'); stream.removeAllListeners('error');
      done({ timedOut });
    };
    const timer = setTimeout(() => finish(true), idleMs);
    stream.on('data', (chunk: Buffer) => chunks.push(chunk));
    stream.on('end', () => finish(false));
    stream.on('error', () => finish(false));
  });
  stream.pause();
  const text = Buffer.concat(chunks).toString('utf8').trim();
  if (!text) return { source: result.timedOut ? 'defaults:stdin-idle' : 'defaults:stdin-empty', value: null };
  if (result.timedOut) throw new Error('stdin JSON did not finish within the read window');
  let value: unknown;
  try { value = JSON.parse(text); } catch (error) { throw new Error(`stdin is not valid JSON: ${(error as Error).message}`); }
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('stdin JSON must be an object');
  return { source: 'stdin', value: value as Record<string, unknown> };
}

const NETWORK_ERRNO = new Set(['ENOTFOUND', 'EAI_AGAIN', 'ECONNREFUSED', 'ENETUNREACH', 'EHOSTUNREACH', 'ETIMEDOUT']);

/**
 * HEAD request to a host, from the harness. Unreachable only for the network errno set or a timeout;
 * any HTTP answer, or another error, counts as reachable so it cannot hide a site problem as a network one.
 */
export function probeHost(host: string, timeoutMs = 8000): Promise<{ reachable: boolean; code?: string; status?: number; note?: string }> {
  return new Promise((done) => {
    const req = https.request({ host, method: 'HEAD', path: '/', timeout: timeoutMs }, (res) => {
      res.resume();
      done({ reachable: true, status: res.statusCode });
    });
    req.on('timeout', () => { req.destroy(); done({ reachable: false, code: 'ETIMEDOUT' }); });
    req.on('error', (error: NodeJS.ErrnoException) => done(NETWORK_ERRNO.has(error.code ?? '')
      ? { reachable: false, code: error.code }
      : { reachable: true, note: `non-network error ${error.code || error.message}` }));
    req.end();
  });
}

// ------------------------------------------------------------ line-JSON RPC

export interface RpcFrame {
  kind: string;
  id?: number;
  outcome?: 'ok' | 'err';
  result?: unknown;
  error?: { code: string; message: string };
  event?: string;
  [key: string]: unknown;
}

export function frameLine(frame: unknown): string {
  return `${JSON.stringify(frame)}\n`;
}

export function requestFrame(id: number, method: Record<string, unknown>): { kind: 'request'; id: number; method: Record<string, unknown> } {
  return { kind: 'request', id, method };
}

export interface RpcClient {
  /** Every `event` frame received, in order. */
  events: RpcFrame[];
  /** Sends one request and resolves with its `ok` result, or rejects with `CODE: message` on `err`. */
  send(id: number, method: Record<string, unknown>): Promise<any>;
  /** Resolves with the first frame matching `predicate`, or rejects after the timeout or when the child closes. */
  waitFor(predicate: (frame: RpcFrame) => boolean, label: string): Promise<RpcFrame>;
}

/**
 * Line-JSON RPC over a child's stdio: one frame per line, responses matched by `id`, events
 * collected. Unparseable lines are skipped. Pending requests reject when the child closes.
 */
export function makeRpcClient(child: ChildProcess, timeoutMs: number): RpcClient {
  const pending = new Map<number, { resolve: (value: unknown) => void; reject: (error: Error) => void; timer: NodeJS.Timeout }>();
  const frames: RpcFrame[] = [];
  const events: RpcFrame[] = [];
  const lines = createInterface({ input: child.stdout as NodeJS.ReadableStream });
  let closed = false;
  lines.on('line', (line) => {
    if (!line.trim()) return;
    let frame: RpcFrame;
    try { frame = JSON.parse(line) as RpcFrame; } catch { return; }
    frames.push(frame);
    if (frame.kind === 'event') events.push(frame);
    if (frame.kind !== 'response') return;
    const waiter = pending.get(frame.outcome === 'ok' || frame.outcome === 'err' ? (frame.id as number) : -1);
    if (!waiter) return;
    pending.delete(frame.id as number);
    clearTimeout(waiter.timer);
    if (frame.outcome === 'err') waiter.reject(new Error(`${frame.error?.code}: ${frame.error?.message}`));
    else waiter.resolve(frame.result);
  });
  child.once('close', (code, signal) => {
    closed = true;
    for (const waiter of pending.values()) waiter.reject(new Error(`engine closed code=${code} signal=${signal || 'none'}`));
    pending.clear();
  });
  const waitFor = (predicate: (frame: RpcFrame) => boolean, label: string) => new Promise<RpcFrame>((resolveWait, reject) => {
    const started = Date.now();
    const poll = () => {
      const found = frames.find(predicate);
      if (found) return resolveWait(found);
      if (closed || Date.now() - started >= timeoutMs) return reject(new Error(`timeout waiting for ${label}`));
      setTimeout(poll, 20);
    };
    poll();
  });
  const send = (id: number, method: Record<string, unknown>) => {
    if (closed) return Promise.reject(new Error('engine already closed'));
    return new Promise<unknown>((resolveResponse, reject) => {
      const timer = setTimeout(() => {
        pending.delete(id);
        reject(new Error(`timeout waiting for response ${id}`));
      }, timeoutMs);
      pending.set(id, { resolve: resolveResponse, reject, timer });
      child.stdin?.write(frameLine(requestFrame(id, method)));
    });
  };
  return { events, send, waitFor };
}

// ------------------------------------------------------------------ evidence

/** Writes a JSON report with a trailing newline. */
export function writeJsonReport(path: string, value: unknown): void {
  writeFileSync(path, `${JSON.stringify(value, null, 2)}\n`);
}

/** A path relative to a root with forward slashes, the key form a resource manifest uses on every platform. */
export function relativeForwardSlashes(root: string, path: string): string {
  return relative(root, path).replaceAll('\\', '/');
}
