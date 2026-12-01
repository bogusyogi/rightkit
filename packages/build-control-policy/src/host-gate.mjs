#!/usr/bin/env node
import { createHash, randomBytes } from 'node:crypto';
import { closeSync, fsyncSync, lstatSync, openSync, readFileSync, readlinkSync, readdirSync, realpathSync, renameSync, statSync, unlinkSync, writeSync } from 'node:fs';
import { homedir } from 'node:os';
import { join, posix, win32 } from 'node:path';
import { spawnSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';

export function packageDigest(root, platform = process.platform) {
  const lines = [];
  const walk = (dir, prefix = '') => {
    for (const name of readdirSync(dir)) {
      const full = join(dir, name);
      const relative = prefix ? `${prefix}/${name}` : name;
      const meta = lstatSync(full);
      if (meta.isSymbolicLink()) lines.push(`${relative}\tlink\t-\t${readlinkSync(full)}`);
      else if (meta.isDirectory()) walk(full, relative);
      else if (meta.isFile()) lines.push(`${relative}\tfile\t${platform !== 'win32' && (meta.mode & 0o111) ? 'x' : '-'}\t${createHash('sha256').update(readFileSync(full)).digest('hex')}`);
      else throw new Error(`unsupported package entry: ${relative}`);
    }
  };
  walk(realpathSync(root));
  lines.sort((a, b) => Buffer.compare(Buffer.from(a), Buffer.from(b)));
  return createHash('sha256').update(lines.map((line) => `${line}\n`).join('')).digest('hex');
}

export function linuxGate({ cwd = process.cwd(), read = readFileSync, realpath = realpathSync, gitTop = defaultGitTop } = {}) {
  const top = gitTop(cwd);
  if (!top) throw new Error('not inside a git checkout; run the gate from the repository');
  const entry = posix.join(top, 'node_modules', '@rightkit', 'release', 'bin', 'rightkit-gate.mjs');
  let target;
  try { target = realpath(entry); } catch { throw new Error(`no ${entry}; install the checkout's dependencies (pnpm install) first`); }
  const marker = '/@rightkit/release/bin/rightkit-gate.mjs';
  if (!target.endsWith(marker)) throw new Error('gate entry resolves outside an @rightkit/release package');
  const packageRoot = target.slice(0, target.length - '/bin/rightkit-gate.mjs'.length);
  const installed = JSON.parse(read(posix.join(packageRoot, 'package.json'), 'utf8')).version;
  const lock = String(read(posix.join(top, 'pnpm-lock.yaml'), 'utf8'));
  const pinned = /^\s+'?@rightkit\/release'?:\n\s+specifier: [^\n]+\n\s+version: ([^\s(]+)/m.exec(lock)?.[1];
  if (!pinned) throw new Error('the checkout\'s pnpm-lock.yaml does not pin @rightkit/release');
  if (installed !== pinned) throw new Error(`installed @rightkit/release ${installed} is not the locked ${pinned}; run pnpm install`);
  return target;
}

function defaultGitTop(cwd) {
  const r = spawnSync('git', ['rev-parse', '--show-toplevel'], { cwd, encoding: 'utf8' });
  return r.status === 0 ? r.stdout.trim() : null;
}

export const GATE_POINTER = 'gate-pointer.json';
export function readGatePointer({ platform = process.platform, root = platform === 'win32' ? 'D:\\.rightkit-managed\\trusted-gates' : '/Volumes/D/.rightkit-managed/trusted-gates', read = readFileSync } = {}) {
  const path = platform === 'win32' ? win32 : posix;
  const file = path.join(root, GATE_POINTER);
  let text;
  try { text = String(read(file)); } catch (error) {
    if (error?.code === 'ENOENT') return null;
    throw new Error(`gate pointer ${file} exists but cannot be read: ${error.message}`);
  }
  let p;
  try { p = JSON.parse(text); } catch (error) { throw new Error(`gate pointer ${file} is not valid JSON: ${error.message}`); }
  if (typeof p?.install !== 'string' || !/^[a-f0-9]{64}$/.test(p.install)) throw new Error(`gate pointer ${file} has no valid install digest`);
  if (typeof p?.node !== 'string' || !p.node.length || !path.isAbsolute(p.node)) throw new Error(`gate pointer ${file} has no absolute pinned node path`);
  return p;
}
export function writeGatePointer({ platform = process.platform, root = platform === 'win32' ? 'D:\\.rightkit-managed\\trusted-gates' : '/Volumes/D/.rightkit-managed/trusted-gates', action, install, version, node } = {}) {
  if (!['promote', 'demote'].includes(action)) throw new Error('gate pointer may only be written by promote/demote');
  const path = platform === 'win32' ? win32 : posix;
  if (!/^[a-f0-9]{64}$/.test(install ?? '') || typeof node !== 'string' || !node.length || !path.isAbsolute(node)) throw new Error('gate pointer needs install digest + absolute pinned node path');
  const target = path.join(root, GATE_POINTER);
  const temp = path.join(root, `${GATE_POINTER}.${process.pid}.${randomBytes(6).toString('hex')}.tmp`);
  const bytes = Buffer.from(`${JSON.stringify({ action, install, version: version ?? null, node, at: new Date().toISOString() })}\n`);
  let fd;
  try {
    fd = openSync(temp, 'wx');
    writeSync(fd, bytes);
    fsyncSync(fd);
    closeSync(fd);
    fd = undefined;
    renameSync(temp, target);
  } catch (error) {
    if (fd !== undefined) { try { closeSync(fd); } catch { } }
    try { unlinkSync(temp); } catch { }
    throw error;
  }
  if (platform !== 'win32') {
    try { const dir = openSync(root, 'r'); try { fsyncSync(dir); } finally { closeSync(dir); } } catch { }
  }
}
const SEMVER = /^(\d+)\.(\d+)\.(\d+)$/;
const newer = (a, b) => { const x = SEMVER.exec(a).slice(1).map(Number); const y = SEMVER.exec(b).slice(1).map(Number); for (let i = 0; i < 3; i += 1) if (x[i] !== y[i]) return x[i] > y[i]; return false; };
export function newestInstalledGate({ platform = process.platform, root = platform === 'win32' ? 'D:\\.rightkit-managed\\trusted-gates' : '/Volumes/D/.rightkit-managed/trusted-gates', read = readFileSync, list = readdirSync } = {}) {
  const join2 = platform === 'win32' ? win32.join : posix.join;
  const sha = (bytes) => createHash('sha256').update(bytes).digest('hex');
  const ENTRY = './node_modules/@rightkit/release/bin/rightkit-gate.mjs';
  const PKG = './node_modules/@rightkit/release/package.json';
  const candidates = [];
  const pointer = readGatePointer({ platform, root, read });
  let entries = [];
  try { entries = list(root); } catch { if (pointer) throw new Error(`gate pointer exists but ${root} cannot be listed`); return null; }
  for (const name of entries) {
    if (!/^[a-f0-9]{64}$/.test(name)) continue;
    let manifest;
    try { manifest = read(join2(root, `${name}.manifest.txt`)); } catch { continue; }
    if (sha(manifest) !== name) continue;
    const lines = new Map(String(manifest).split('\n').map((l) => l.split('\t')).filter((f) => f.length === 4 && f[1] === 'file').map((f) => [f[0], f[3]]));
    const pkgDir = join2(root, name, 'node_modules', '@rightkit', 'release');
    const entry = join2(pkgDir, 'bin', 'rightkit-gate.mjs');
    let version;
    try {
      const pkgBytes = read(join2(pkgDir, 'package.json'));
      if (lines.get(PKG) !== sha(pkgBytes) || lines.get(ENTRY) !== sha(read(entry))) continue;
      const manifestJson = JSON.parse(String(pkgBytes));
      version = manifestJson?.name === '@rightkit/release' ? manifestJson.version : null;
    } catch { continue; }
    if (typeof version !== 'string' || !SEMVER.test(version)) continue;
    candidates.push({ version, entry, install: name, files: lines });
  }
  candidates.sort((a, b) => (newer(a.version, b.version) ? -1 : newer(b.version, a.version) ? 1 : a.install < b.install ? -1 : a.install > b.install ? 1 : 0));
  const intactInstall = (c) => {
    for (const [rel, digest] of c.files) {
      try { if (sha(read(join2(root, c.install, ...rel.replace(/^\.\//, '').split('/')))) !== digest) return false; } catch { return false; }
    }
    return true;
  };
  const missingFor = (c) => missingModules(c.files, (rel) => String(read(join2(root, c.install, ...rel.replace(/^\.\//, '').split('/')))));
  if (pointer) {
    const pointed = candidates.find((c) => c.install === pointer.install);
    if (!pointed) throw new Error(`gate pointer names install ${pointer.install.slice(0, 12)}, which is not a sealed install here (its manifest or package files are missing or do not match); promote an intact install`);
    if (!intactInstall(pointed)) throw new Error(`gate pointer install ${pointer.install.slice(0, 12)} (${pointed.version}) is not used: a file no longer matches its manifest; promote an intact install`);
    return { version: pointed.version, entry: pointed.entry, install: pointed.install, skipped: [], missing: missingFor(pointed) };
  }
  const skipped = [];
  for (const c of candidates) {
    if (!intactInstall(c)) { skipped.push({ version: c.version, install: c.install, reason: 'a file no longer matches its manifest' }); continue; }
    return { version: c.version, entry: c.entry, install: c.install, skipped, missing: missingFor(c) };
  }
  return skipped.length ? { version: null, entry: null, install: null, skipped } : null;
}

const PACKAGE_PREFIX = './node_modules/@rightkit/release/';
export function missingModules(files, text) {
  const seen = new Set(); const queue = ['bin/rightkit-gate.mjs']; const missing = [];
  while (queue.length) {
    const file = queue.pop();
    if (seen.has(file)) continue;
    seen.add(file);
    if (!files.has(PACKAGE_PREFIX + file)) { missing.push(file); continue; }
    if (!/\.m?js$/.test(file)) continue;
    let source;
    try { source = text(PACKAGE_PREFIX + file); } catch { missing.push(file); continue; }
    for (const re of [/\bfrom\s+["'](\.{1,2}\/[^"']+)["']/g, /\bimport\s+["'](\.{1,2}\/[^"']+)["']/g, /\bimport\(\s*["'](\.{1,2}\/[^"']+)["']\s*\)/g]) {
      for (const m of source.matchAll(re)) {
        if (!/\.(?:mjs|cjs|js|json)$/.test(m[1])) continue;
        const target = posix.normalize(posix.join(posix.dirname(file), m[1]));
        if (!target.startsWith('..')) queue.push(target);
      }
    }
  }
  return missing.sort();
}
export function pinnedGate({ platform = process.platform, home = homedir(), read = readFileSync, realpath = realpathSync, treeHash = packageDigest, cwd, gitTop } = {}) {
  if (platform === 'linux') return linuxGate({ cwd, read, realpath, ...(gitTop ? { gitTop } : {}) });
  const config = platform === 'darwin' ? join(home, 'Library', 'Application Support', 'RightKit', 'build-control', 'config.json')
    : platform === 'win32' ? 'D:\\.rightkit-managed\\config.json' : null;
  if (!config) throw new Error('host gate is available on managed Mac and Windows hosts and on Linux only');
  const parsed = JSON.parse(read(config, 'utf8'));
  const pin = parsed?.admission?.trustedEntry ?? parsed?.buildRules?.checkAdmission?.trustedGate;
  if (typeof pin?.path !== 'string' || !(platform === 'win32' ? win32 : posix).isAbsolute(pin.path) || !/^[a-f0-9]{64}$/.test(pin.sha256 ?? '') || (pin.treeSha256 !== undefined && !/^[a-f0-9]{64}$/.test(pin.treeSha256))) throw new Error('trusted gate pin is missing or invalid');
  const target = realpath(pin.path);
  const digest = createHash('sha256').update(read(target)).digest('hex');
  if (digest !== pin.sha256) throw new Error('trusted gate entry digest does not match host pin');
  const normalized = pin.path.replaceAll('\\', '/');
  const marker = '/node_modules/@rightkit/release/';
  const end = normalized.lastIndexOf(marker);
  if (end < 0) throw new Error('trusted gate is outside its pinned package');
  const packageRoot = normalized.slice(0, end + marker.length - 1);
  if (pin.treeSha256 !== undefined && treeHash(packageRoot, platform) !== pin.treeSha256) throw new Error('trusted gate package digest does not match host pin');
  return target;
}

export function trustedGate(options = {}) {
  const newest = newestInstalledGate(options);
  for (const s of newest?.skipped ?? []) (options.warn ?? ((line) => console.error(line)))(`rightkit-host-gate: installed gate ${s.version} (${s.install.slice(0, 12)}) is not used: ${s.reason}`);
  if (newest?.missing?.length) (options.warn ?? ((line) => console.error(line)))(`rightkit-host-gate: installed gate ${newest.version} is INCOMPLETE: it loads ${newest.missing.slice(0, 3).join(', ')}${newest.missing.length > 3 ? ` and ${newest.missing.length - 3} more` : ''}, which its package does not contain; whatever needs that will fail. Install a fixed @rightkit/release (rustright-install trusted-gate).`);
  if (newest && !newest.entry) throw new Error(`no installed gate is intact (${newest.skipped.length} install(s) passed over, listed above); install a published @rightkit/release with rustright-install trusted-gate`);
  return newest ? newest.entry : pinnedGate(options);
}

export function pinnedNode({ isFile = (file) => { try { return statSync(file).isFile(); } catch { return false; } }, ...options } = {}) {
  const pointer = readGatePointer(options);
  if (!pointer) return process.execPath;
  if (!isFile(pointer.node)) throw new Error(`gate pointer pins node at ${pointer.node}, which is not a file; promote again with a present node`);
  return pointer.node;
}
export function main(args = process.argv.slice(2)) {
  try {
    const gate = trustedGate();
    const child = spawnSync(pinnedNode(), [gate, ...args], { stdio: 'inherit', env: process.env, windowsHide: true });
    if (child.error) throw child.error;
    return child.status ?? 1;
  } catch (error) {
    console.error(`rightkit-host-gate: ${error.message}`);
    return 1;
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) process.exit(main());
