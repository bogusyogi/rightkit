import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { fileURLToPath } from 'node:url';
import { installIdentity } from './dependency-identity.mjs';
import { answerKey, fileMarks, recallAnswer, rememberAnswer } from './resident-answers.mjs';
import { resolveOnPath } from './tool-version-memo.mjs';

const PER_RUN_BOOKKEEPING = /^(?:RK_GATE_|RUSTRIGHT_|RIGHTKIT_BUILD_OWNERSHIP$|RIGHTKIT_CARRIED_CARGO_MAP$|RK_DIRECT_RECEIPT$|PKG_CONFIG_PATH$|PKG_CONFIG_LIBDIR$)/;

const hash = (bytes) => crypto.createHash('sha256').update(bytes).digest('hex');
const inside = (p, dir) => p === dir || p.startsWith(dir + path.sep);
const CONFIG_CODES = new Set(['config-list-failed', 'config-path-query-failed', 'config-list-empty', 'config-json-invalid', 'config-path-unknown', 'config-file-unreadable']);
const safeError = (error, fallback) => CONFIG_CODES.has(error?.reuseCode) ? error.reuseCode : fallback;

export function dependencyDigest(snapshot, dirs, { manifest = null } = {}) {
  const h = crypto.createHash('sha256'), seen = new Set(), pending = [];
  let count = 0;
  const root = fs.realpathSync(snapshot);
  const note = (kind, p, mode = null, value = null) => {
    if (!manifest) return;
    if (manifest.length >= 800000) { manifest.truncated = true; return; }
    manifest.push({ kind, pathHash: hash(p), ...(mode === null ? {} : { mode }), ...(value === null ? {} : { valueHash: value }) });
  };
  const walk = (p) => {
    if (++count > 400000) throw new Error('dependency fingerprint exceeds limit');
    const st = fs.lstatSync(p);
    h.update(`${p}\0${st.mode}\0`);
    if (st.isSymbolicLink()) {
      const target = fs.readlinkSync(p);
      h.update(`link\0${target}\0`); if (manifest) note('link', p, st.mode, hash(target));
      try { pending.push(fs.realpathSync(p)); } catch (e) { if (e.code !== 'ENOENT') throw e; h.update('dangling\0'); note('dangling', p); }
    } else if (st.isDirectory()) {
      h.update('dir\0'); note('dir', p, st.mode);
      for (const name of fs.readdirSync(p).sort()) walk(path.join(p, name));
    } else if (st.isFile()) { const digest = hash(fs.readFileSync(p)); h.update(`file\0${digest}\0`); note('file', p, st.mode, digest); }
    else throw new Error('unsupported dependency entry');
  };
  for (const dir of [...dirs].sort()) {
    h.update(`root\0${dir}\0`); note('root', dir);
    try { walk(path.join(snapshot, dir)); } catch (e) { if (e.code !== 'ENOENT' && e.code !== 'ENOTDIR') throw e; h.update('absent\0'); note('absent', dir); }
  }
  while (pending.length) {
    const p = pending.shift();
    if (seen.has(p)) continue;
    seen.add(p);
    if (p === path.parse(p).root || inside(root, p)) throw new Error('dependency link resolves to snapshot ancestor');
    h.update('target\0'); note('target', p); walk(p);
  }
  return h.digest('hex');
}

export function captureDependencyManifest(snapshot, dirs) {
  const entries = [];
  const digest = dependencyDigest(snapshot, dirs, { manifest: entries });
  return { digest, entries, complete: !entries.truncated };
}

function dependencyProof(snapshot, dirs, diagnosticsEnabled) {
  let capture = null;
  if (diagnosticsEnabled) { try { capture = captureDependencyManifest(snapshot, dirs); } catch { capture = null; } }
  return { digest: installIdentity(snapshot, dirs), capture };
}

function writeDiagnostic(dir, phase, root, inputs, components, capture) {
  if (!dir || !path.isAbsolute(dir) || !capture.complete) return;
  let temp;
  try {
    const scratch = fs.realpathSync(process.platform === 'win32' ? 'D:\\scratch' : '/Volumes/D/scratch');
    const target = fs.realpathSync(dir);
    if (!inside(target, scratch) || !fs.statSync(target).isDirectory()) return;
    const file = path.join(target, `dependency-${phase}-${process.pid}-${crypto.randomBytes(8).toString('hex')}.json`);
    temp = `${file}.tmp`;
    fs.writeFileSync(temp, JSON.stringify({ schema: 'rightkit.dependency-manifest/1', phase, rootHash: hash(root), inputs, components, ...capture }), { flag: 'wx' });
    fs.renameSync(temp, file);
  } catch { if (temp) { try { fs.unlinkSync(temp); } catch {} }  }
}

export async function capturePostClassADiagnostics({ checkout, snapshot, commit, roots, diagnosticDir }) {
  if (!diagnosticDir || !Array.isArray(roots)) return;
  try {
    const { treeEntries, dependencyDirs } = await import('./snapshot.mjs');
    const entries = treeEntries(checkout, commit);
    const fold = (s) => process.platform === 'darwin' || process.platform === 'win32' ? s.toLowerCase() : s;
    const dirOf = (p) => p.includes('/') ? p.slice(0, p.lastIndexOf('/')) : '';
    const lockRoots = entries.filter((e) => e.path === 'pnpm-lock.yaml' || e.path.endsWith('/pnpm-lock.yaml')).map((e) => fold(dirOf(e.path))).filter((p) => !p.split('/').includes('node_modules'));
    const nearestLock = (member) => lockRoots.filter((r) => !r || member === r || member.startsWith(`${r}/`)).sort((a, b) => b.length - a.length)[0];
    const generated = [...dependencyDirs(entries, 'linux')];
    for (const root of roots) {
      const owner = fold(path.relative(snapshot, path.resolve(snapshot, root)).split(path.sep).join('/'));
      const dirs = generated.filter((d) => nearestLock(fold(dirOf(d))) === owner);
      writeDiagnostic(diagnosticDir, 'after-a', root, null, null, captureDependencyManifest(snapshot, dirs));
    }
  } catch {  }
}

export function windowsPnpmIdentity(env, options = {}) {
  const explained = explainWindowsPnpm(env, options);
  return explained.components;
}

const CMD_SHIM_RUN = [
  // pnpm 12.29 restores the console title. Bind only its exact preamble and a literal relative target (#2361).
  /^@GOTO #_undefined_# 2>NUL \|\| \(IF "%_PNPM_RESTORE_TITLE%"=="1" TITLE %COMSPEC%\) & "%~dp0\\(?![\\/])((?:[^"%!:\r\n\\/]+\\)*pnpm\.exe)"[ \t]+%\*[ \t]*$/,
  /^\s*@?"%~dp0\\?([^"%]+)"\s+%\*\s*$/,
  /^\s*@?"%dp0%\\?([^"%]+)"\s+%\*\s*$/,
  /^\s*@?"([A-Za-z]:\\[^"%]+)"\s+%\*\s*$/,
];

export function explainWindowsPnpm(env, { exists = (f) => { try { return fs.statSync(f).isFile(); } catch { return false; } }, readFile = (f) => fs.readFileSync(f), execPath = process.execPath, pathsOnly = false } = {}) {
  const w = path.win32;
  const pathKey = Object.keys(env ?? {}).find((k) => k.toLowerCase() === 'path');
  const exts = String(env?.PATHEXT || '.COM;.EXE;.BAT;.CMD').split(';').filter(Boolean).map((e) => e.toLowerCase());
  let found = null;
  for (const dir of String(env?.[pathKey] ?? '').split(';').filter(Boolean)) {
    if (!w.isAbsolute(dir)) continue;
    for (const ext of exts) { const f = w.join(dir, `pnpm${ext}`); if (exists(f)) { found = f; break; } }
    if (found) break;
  }
  const none = (why, extra = {}) => ({ components: null, found, why, ...extra });
  if (!found) return none('no pnpm on an absolute PATH entry');
  const named = pathsOnly ? (f) => [f, ''] : (f) => [f, hash(readFile(f))];
  if (/\.(exe|com)$/i.test(found)) return { components: [named(found)], found, why: null };
  if (!/\.(cmd|bat)$/i.test(found)) return none(`${w.extname(found) || 'no extension'} is not a program or a cmd shim`);
  const text = readFile(found).toString('utf8');
  const runs = text.split(/\r?\n/).filter((l) => l.includes('%*'));
  if (runs.length !== 1) return none(`the shim has ${runs.length} lines that pass arguments, not one`, { run: runs.slice(0, 3).map((l) => l.trim().slice(0, 200)) });
  const run = runs[0].trim().slice(0, 200);
  const m = CMD_SHIM_RUN.map((re) => re.exec(runs[0])).find(Boolean);
  if (!m) return none('the shim line names no program by its own path', { run });
  const target = w.resolve(w.dirname(found), m[1]);
  if (/\.(m?js|cjs)$/i.test(target)) return exists(target) ? { components: [named(found), named(target), named(execPath)], found, why: null } : none(`${target} does not exist`, { run });
  const candidates = /\.(exe|com)$/i.test(target) ? [target] : w.extname(target) ? [] : ['.exe', '.com'].map((ext) => target + ext);
  if (!candidates.length) return none(`${target} is neither a program nor a script`, { run });
  for (const file of candidates) {
    if (!exists(file)) continue;
    const bytes = readFile(file);
    if (bytes.subarray(0, 2).toString('latin1') !== 'MZ') return none(`${file} is not a Windows program`, { run });
    return { components: [named(found), pathsOnly ? [file, ''] : [file, hash(bytes)]], found, why: null };
  }
  return none(`${candidates.join(' or ')} does not exist`, { run });
}

function pnpmIdentity(env) {
  if (process.platform === 'win32') return windowsPnpmIdentity(env);
  for (const dir of String(env.PATH ?? '').split(path.delimiter)) {
    if (!dir || !path.isAbsolute(dir)) continue;
    const p = path.join(dir, 'pnpm');
    let data, real;
    try { real = fs.realpathSync(p); fs.accessSync(real, fs.constants.X_OK); data = fs.readFileSync(real); } catch { continue; }
    const components = [[real, hash(data)]];
    if (data.subarray(0, 2).toString() === '#!') {
      const text = data.toString('utf8');
      const matches = [...text.matchAll(/^exec "\$basedir\/([^"\n]+)"\s+"\$@"\s*$/gm)];
      if (matches.length !== 1) return null;
      const target = fs.realpathSync(path.resolve(path.dirname(real), matches[0][1]));
      const bytes = fs.readFileSync(target);
      if (bytes.subarray(0, 2).toString() === '#!') return null;
      components.push([target, hash(bytes)]);
    }
    return components;
  }
  return null;
}

function packageIdentity() {
  const root = path.dirname(fileURLToPath(import.meta.url)), rows = [];
  const walk = (dir) => { for (const name of fs.readdirSync(dir).sort()) { if (name === 'node_modules' || name.startsWith('.')) continue; const p = path.join(dir, name), st = fs.lstatSync(p); if (st.isDirectory()) walk(p); else if (st.isFile()) rows.push([path.relative(root, p), st.mode, hash(fs.readFileSync(p))]); else throw new Error('unsupported gate entry'); } };
  walk(root); return hash(JSON.stringify(rows));
}

export function canonicalConfigFingerprint(effective, files) {
  const canonical = (v) => Array.isArray(v) ? v.map(canonical) : v && typeof v === 'object' ? Object.fromEntries(Object.keys(v).sort().map((key) => [key, canonical(v[key])])) : v;
  return hash(JSON.stringify({ effective: canonical(effective), files }));
}

const PNPM_CONFIG_ANSWERS = new Map();
export const forgetPnpmConfigAnswers = () => PNPM_CONFIG_ANSWERS.clear();
export function pnpmConfigDependencies({ dir, env, platform = process.platform, execPath = process.execPath }) {
  const e = env ?? {};
  const files = [];
  let program = null;
  const packageJsonAbove = (file) => { let at = path.dirname(file); for (let i = 0; i < 4; i += 1) { files.push(path.join(at, 'package.json')); if (path.dirname(at) === at) break; at = path.dirname(at); } };
  if (platform === 'win32') {
    const small = (f) => { try { if (fs.statSync(f).size <= (1 << 20)) return fs.readFileSync(f); const fd = fs.openSync(f, 'r'); try { const b = Buffer.alloc(2); fs.readSync(fd, b, 0, 2, 0); return b; } finally { fs.closeSync(fd); } } catch { return Buffer.alloc(0); } };
    let identity = null;
    try { identity = windowsPnpmIdentity(e, { execPath, readFile: small, pathsOnly: true }); } catch { identity = null; }
    if (Array.isArray(identity) && identity.length) {
      program = identity[0][0];
      for (const [f] of identity) files.push(f);
      if (identity[1]) packageJsonAbove(identity[1][0]);
    }
  } else {
    const found = resolveOnPath('pnpm', { env: e, platform });
    if (found) {
      program = found; files.push(found);
      let real = found; try { real = fs.realpathSync(found); } catch { real = found; }
      if (real !== found) files.push(real);
      packageJsonAbove(real); files.push(execPath);
    }
  }
  for (let at = path.resolve(String(dir)); ; at = path.dirname(at)) {
    for (const name of ['.npmrc', 'pnpm-workspace.yaml', 'package.json']) files.push(path.join(at, name));
    if (path.dirname(at) === at) break;
  }
  const home = platform === 'win32' ? (e.USERPROFILE ?? e.HOME) : e.HOME;
  if (home) files.push(path.join(home, '.npmrc'), path.join(home, '.config', 'pnpm', 'rc'), path.join(home, 'Library', 'Preferences', 'pnpm', 'rc'));
  if (e.LOCALAPPDATA) files.push(path.join(e.LOCALAPPDATA, 'pnpm', 'config', 'rc'));
  if (e.XDG_CONFIG_HOME) files.push(path.join(e.XDG_CONFIG_HOME, 'pnpm', 'rc'));
  files.push(path.join(path.dirname(execPath), 'etc', 'npmrc'), path.join(path.dirname(execPath), 'node_modules', 'npm', 'npmrc'));
  const corepackHome = e.COREPACK_HOME ?? (platform === 'win32' ? (e.LOCALAPPDATA ? path.join(e.LOCALAPPDATA, 'node', 'corepack') : null) : (home ? path.join(home, '.cache', 'node', 'corepack') : null));
  if (corepackHome) files.push(path.join(corepackHome, 'lastKnownGood.json'));
  for (const [name, value] of Object.entries(e)) if (/^npm_config_(userconfig|globalconfig)$/i.test(name) && typeof value === 'string' && path.isAbsolute(value)) files.push(value);
  return { program, files: [...new Set(files)] };
}

export function pnpmVersionSwitchInputs({ dir }) {
  let pin = '', manageVersions = '';
  for (let at = path.resolve(String(dir)); ; at = path.dirname(at)) {
    if (!pin) {
      try {
        const pm = JSON.parse(fs.readFileSync(path.join(at, 'package.json'), 'utf8'))?.packageManager;
        if (typeof pm === 'string' && pm) { const m = /^pnpm@(\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?)(?:\+.*)?$/.exec(pm.trim()); pin = m ? m[1] : `other:${pm}`; }
      } catch {  }
    }
    if (!manageVersions) {
      for (const name of ['pnpm-workspace.yaml', '.npmrc']) {
        try { const m = /manage-package-manager-versions["']?\s*[:=]\s*["']?([A-Za-z0-9._-]+)/.exec(fs.readFileSync(path.join(at, name), 'utf8')); if (m) { manageVersions = m[1]; break; } } catch {  }
      }
    }
    if (path.dirname(at) === at) break;
  }
  return { pin, manageVersions };
}

const PROBE_ONLY_PNPM_ENV = /^(?:npm_config_ignore_pnpmfile|npm_config_ignore_scripts|pnpm_config_ignore_pnpmfile|pnpm_config_ignore_scripts|COREPACK_ENABLE_AUTO_PIN|RIGHTKIT_CARGO_SCAN)$/i;
function pnpmVersionKeyOf({ cwd, env, remember }) {
  const dependencies = remember ? pnpmConfigDependencies({ dir: cwd, env }) : null;
  if (!dependencies?.program) return { key: null, dependencies };
  const switches = pnpmVersionSwitchInputs({ dir: cwd });
  const noPin = !switches.pin && !switches.manageVersions;
  const lastingEnv = Object.entries(env ?? {}).filter(([name]) => !PER_RUN_BOOKKEEPING.test(String(name).toUpperCase()) && !(noPin && PROBE_ONLY_PNPM_ENV.test(String(name)))).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
  return { key: answerKey(['rightkit.pnpm-version-answer/4', dependencies.program, lastingEnv, switches]), dependencies };
}
export function pnpmVersionAnswer({ cwd, env, remember = false, run, ask }) {
  const { key, dependencies } = pnpmVersionKeyOf({ cwd, env, remember });
  const kept = key ? recallAnswer(key, { env, ...(ask ? { ask } : {}) }) : null;
  if (kept) return kept;
  const marks = key ? fileMarks(dependencies.files) : null;
  const version = run();
  if (key && typeof version === 'string' && /^\d+\.\d+\.\d+/.test(version)) rememberAnswer(key, version, marks, { env, ...(ask ? { ask } : {}) });
  return version;
}
export async function pnpmVersionAnswerAsync({ cwd, env, remember = false, run, ask }) {
  const { key, dependencies } = pnpmVersionKeyOf({ cwd, env, remember });
  const kept = key ? recallAnswer(key, { env, ...(ask ? { ask } : {}) }) : null;
  if (kept) return { version: kept, kept: true };
  const marks = key ? fileMarks(dependencies.files) : null;
  const version = await run();
  if (key && typeof version === 'string' && /^\d+\.\d+\.\d+/.test(version)) rememberAnswer(key, version, marks, { env, ...(ask ? { ask } : {}) });
  return { version, kept: false };
}

export function pnpmConfigIdentity({ dir, env, spawn, remember = false }) {
  const fail = (code) => { const e = new Error(code); e.reuseCode = code; throw e; };
  const dependencies = pnpmConfigDependencies({ dir, env });
  const marksNow = fileMarks(dependencies.files);
  const lastingEnv = Object.entries(env ?? {}).filter(([name]) => !PER_RUN_BOOKKEEPING.test(String(name).toUpperCase())).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
  const scope = hash(JSON.stringify([path.resolve(String(dir)), lastingEnv, marksNow]));
  const lastingKey = (args) => (remember && dependencies.program ? answerKey(['rightkit.pnpm-config-answer/2', path.resolve(String(dir)), lastingEnv, args]) : null);
  const ask = (args) => {
    const key = `${scope}\u0000${args.join(' ')}`;
    if (PNPM_CONFIG_ANSWERS.has(key)) return PNPM_CONFIG_ANSWERS.get(key);
    const lasting = lastingKey(args);
    const kept = lasting ? recallAnswer(lasting, { env }) : null;
    if (kept !== null) { PNPM_CONFIG_ANSWERS.set(key, kept); return kept; }
    const r = spawn('pnpm', ['config', ...args], { cwd: dir, env, maxBuffer: 1 << 24 });
    if (r?.status !== 0 || r?.error || r?.signal) fail(args[0] === 'list' ? 'config-list-failed' : 'config-path-query-failed');
    const answer = String(r.stdout ?? '').trim();
    PNPM_CONFIG_ANSWERS.set(key, answer);
    if (lasting && (answer || args[0] !== 'list')) rememberAnswer(lasting, answer, marksNow, { env });
    return answer;
  };
  const effective = ask(['list', '--json']);
  if (!effective) fail('config-list-empty');
  let parsed;
  try { parsed = JSON.parse(effective); } catch { fail('config-json-invalid'); }
  const user = ask(['get', 'userconfig']);
  const global = ask(['get', 'globalconfig']);
  const home = process.platform === 'win32' ? (env.USERPROFILE ?? env.HOME) : env.HOME;
  const userPath = user && user !== 'undefined' && user !== 'null' ? user : (home ? path.join(home, '.npmrc') : null);
  if (!userPath || !path.isAbsolute(userPath) || !global || global === 'undefined' || global === 'null' || !path.isAbsolute(global)) fail('config-path-unknown');
  const file = (p) => {
    try { return [p, fs.realpathSync(p), hash(fs.readFileSync(p))]; }
    catch (e) { if (e.code === 'ENOENT') return [p, 'absent']; fail('config-file-unreadable'); }
  };
  return canonicalConfigFingerprint(parsed, [file(userPath), file(global)]);
}

export function preparationInputComponents({ source, toolchain, config, store, env }) {
  const environment = Object.entries(env ?? {}).filter(([name]) => !PER_RUN_BOOKKEEPING.test(String(name).toUpperCase())).sort(([a], [b]) => a.localeCompare(b));
  return Object.fromEntries(Object.entries({ source, toolchain, config, store, environment }).map(([name, value]) => [name, hash(JSON.stringify(value))]));
}

export function snapshotDependencyReuse({ checkout, snapshot, tree, root, dirs, filters, storeDir, version, env, spawn, diagnostic = {}, remember = false }) {
  let stage = 'pnpm-identity';
  try {
    const executable = pnpmIdentity(env);
    if (!executable) { diagnostic.setup = 'pnpm-unresolved'; return null; }
    stage = 'git-common';
    const git = spawn('git', ['rev-parse', '--path-format=absolute', '--git-common-dir'], { cwd: checkout, env });
    if (git?.status !== 0) { diagnostic.setup = 'git-common-failed'; return null; }
    const common = String(git.stdout ?? '').trim();
    if (!common) { diagnostic.setup = 'git-common-empty'; return null; }
    const cacheDir = path.join(path.resolve(checkout, common), 'rightkit-gate-dependency-preparation');
    const recordPath = path.join(cacheDir, `${hash(`${fs.realpathSync(snapshot)}\0${root}`)}.json`);
    stage = 'config';
    const config = pnpmConfigIdentity({ dir: path.resolve(snapshot, root), env, spawn, remember });
    stage = 'input-identity';
    const components = preparationInputComponents({ source: { checkout: fs.realpathSync(checkout), snapshot: fs.realpathSync(snapshot), tree, root, dirs: [...dirs].sort(), filters }, toolchain: { pnpm: executable, version, node: [fs.realpathSync(process.execPath), hash(fs.readFileSync(process.execPath)), process.version], platform: [process.platform, process.arch], gate: packageIdentity() }, config, store: fs.realpathSync(storeDir), env });
    const inputs = hash(JSON.stringify(components));
    const diagnosticDir = env.RIGHTKIT_PREPARATION_DIAGNOSTIC_DIR;
    let digestChecks = 0;
    diagnostic.setup = 'ready';
    return {
      get digestChecks() { return digestChecks; },
      matches() {
        let phase = 'config';
        try {
          if (pnpmConfigIdentity({ dir: path.resolve(snapshot, root), env, spawn, remember }) !== config) { diagnostic.match = 'config-changed'; return false; }
          phase = 'record';
          const record = JSON.parse(fs.readFileSync(recordPath, 'utf8'));
          if (record.schema !== 5 || !record.components || typeof record.components !== 'object' || typeof record.dependencies !== 'string') { diagnostic.match = 'record-invalid'; return false; }
          const changed = Object.keys(components).filter((key) => record.components[key] !== components[key]);
          if (changed.length || record.inputs !== inputs) { diagnostic.match = 'record-mismatch'; diagnostic.components = changed.length ? changed.join(',') : 'aggregate'; if (diagnosticDir) { try { writeDiagnostic(diagnosticDir, 'lookup', root, inputs, components, captureDependencyManifest(snapshot, dirs)); } catch {} } return false; }
          phase = 'digest'; digestChecks++;
          const { digest, capture } = dependencyProof(snapshot, dirs, diagnosticDir);
          const ok = record.dependencies === digest;
          if (capture) writeDiagnostic(diagnosticDir, 'lookup', root, inputs, components, capture);
          diagnostic.match = ok ? 'hit' : 'dependency-mismatch'; return ok;
        } catch (e) { diagnostic.match = safeError(e, phase === 'record' && e.code === 'ENOENT' ? 'record-missing' : `${phase}-error`); return false; }
      },
      save() {
        let phase = 'config';
        try {
          if (pnpmConfigIdentity({ dir: path.resolve(snapshot, root), env, spawn, remember }) !== config) { diagnostic.save = 'config-changed'; return; }
          phase = 'digest';
          digestChecks++;
          const { digest, capture } = dependencyProof(snapshot, dirs, diagnosticDir);
          const record = JSON.stringify({ schema: 5, inputs, components, dependencies: digest });
          phase = 'write';
          fs.mkdirSync(cacheDir, { recursive: true });
          const temp = `${recordPath}.${process.pid}.${crypto.randomBytes(8).toString('hex')}.tmp`;
          fs.writeFileSync(temp, record, { flag: 'wx' }); fs.renameSync(temp, recordPath);
          if (capture) writeDiagnostic(diagnosticDir, 'save', root, inputs, components, capture);
          diagnostic.save = 'saved';
        } catch (e) { diagnostic.save = safeError(e, `${phase}-error`); }
      },
    };
  } catch (e) { diagnostic.setup = safeError(e, `${stage}-error`); return null; }
}
