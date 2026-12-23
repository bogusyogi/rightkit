import { createHash } from 'node:crypto';
import { existsSync, readFileSync, realpathSync, statSync } from 'node:fs';
import { homedir, tmpdir as osTmpdir, userInfo } from 'node:os';
import { posix, win32 } from 'node:path';
import path from 'node:path';

const REDIRECTED_PROFILE = /[\\/]ClaudeProfiles(?:[\\/]|$)/i;
// An agent session runs with HOME, USERPROFILE, LOCALAPPDATA, APPDATA and TEMP redirected under ClaudeProfiles\<profile>. Machine-level host
// paths (managed roots, the gate, protected credentials, runner approvals, installed-QA scratch) belong to the real account, so when any of
// those values sits in a ClaudeProfiles tree they come from the account itself. An ordinary custom HOME or LOCALAPPDATA is left as given.
// A home passed on purpose (not the process's own HOME, USERPROFILE or homedir() handed through) always wins.
// Limit: on Windows an ordinary (non-redirected) LOCALAPPDATA still decides controlRoot and runtimeRoot, even with a passed home.
export function realHostPaths({ env = process.env, platform = process.platform, home, tmp = osTmpdir(), userInfoFn = userInfo, exists = existsSync } = {}) {
  const win = platform === 'win32';
  const paths = win ? win32 : posix;
  const given = home ?? (env.HOME || env.USERPROFILE || homedir());
  const observed = [given, env.HOME, env.USERPROFILE, env.LOCALAPPDATA, env.APPDATA, env.TEMP, env.TMP, env.TMPDIR, tmp];
  const chosen = home !== undefined && ![env.HOME, env.USERPROFILE, homedir()].includes(home);
  const own = (value) => (chosen && REDIRECTED_PROFILE.test(value ?? '') ? undefined : value);
  const asGiven = () => ({
    redirected: false,
    home: given,
    localAppData: own(env.LOCALAPPDATA) || paths.join(given, 'AppData', 'Local'),
    appData: own(env.APPDATA) || paths.join(given, 'AppData', 'Roaming'),
    tmpdir: tmp,
  });
  if (chosen || !observed.some((value) => typeof value === 'string' && REDIRECTED_PROFILE.test(value))) return asGiven();
  let real;
  try {
    if (platform === 'darwin') real = userInfoFn().homedir;
    else if (win) {
      const candidate = win32.join(env.SystemDrive || 'C:', 'Users', userInfoFn().username);
      real = exists(candidate) ? candidate : undefined;
    }
  } catch { real = undefined; }
  if (!real) return asGiven();
  return {
    redirected: true,
    home: real,
    localAppData: win ? win32.join(real, 'AppData', 'Local') : paths.join(real, 'Library'),
    appData: win ? win32.join(real, 'AppData', 'Roaming') : paths.join(real, 'Library', 'Application Support'),
    tmpdir: win ? win32.join(real, 'AppData', 'Local', 'Temp') : '/tmp',
  };
}
export const envNamed = (env, name) => {
  for (const key of [`RUSTRIGHT_${name}`, `RIGHTKIT_${name}`]) if (typeof env?.[key] === 'string' && env[key] !== '') return env[key];
  return undefined;
};

export function resolveManagedRoots({ env = process.env, platform = process.platform, home = homedir(), host = realHostPaths({ env, platform, home }), controlRoot, dataRoot, gateRoot, runtimeRoot, layout, windowsControlDefault = 'localappdata', isDir } = {}) {
  const paths = platform === 'win32' ? win32 : posix;
  home = host.home;
  layout ??= platform === process.platform ? detectLayout({ env, platform, home, controlRoot, dataRoot, gateRoot, runtimeRoot, windowsControlDefault, isDir }) : 'rustright';
  if (layout !== 'rustright' && layout !== 'legacy') throw new Error(`managed roots layout must be rustright or legacy, not ${String(layout)}`);
  const legacyLayout = layout === 'legacy';
  const legacyRoot = platform === 'win32' ? 'D:\\.rightkit-managed' : '/Volumes/D/.rightkit-managed';
  const managedPlatform = platform === 'darwin' || platform === 'win32';
  const previousDataRoot = managedPlatform ? legacyRoot : paths.join(home, '.local', 'state', 'rightkit');
  const defaultDataRoot = legacyLayout ? previousDataRoot
    : platform === 'win32' ? 'D:\\.rustright' : platform === 'darwin' ? '/Volumes/D/.rustright' : paths.join(home, '.local', 'state', 'rustright');
  const namedDataRoot = dataRoot ?? (envNamed(env, 'DATA_ROOT') || envNamed(env, 'MANAGED_ROOT') || envNamed(env, 'EXTERNAL_ROOT'));
  dataRoot = namedDataRoot ?? defaultDataRoot;
  gateRoot = legacyLayout ? dataRoot : gateRoot ?? (envNamed(env, 'GATE_ROOT') || namedDataRoot) ?? previousDataRoot;
  const buildLeaf = legacyLayout ? LEGACY_BUILD_DIR : BUILD_DIR;
  const product = legacyLayout ? 'RightKit' : 'RustRight';
  const localAppData = () => host.localAppData;
  controlRoot ??= envNamed(env, 'CONTROL_ROOT') || (platform === 'darwin'
    ? paths.join(home, 'Library', 'Application Support', product, 'build-control')
    : platform === 'win32' && windowsControlDefault === 'localappdata' ? paths.join(localAppData(), product, 'build-control') : dataRoot);
  runtimeRoot ??= envNamed(env, 'RUNTIME_ROOT') || (platform === 'darwin' ? paths.join(home, 'Library', 'Application Support', 'RustRight') : platform === 'win32' ? (windowsControlDefault === 'localappdata' ? paths.join(localAppData(), 'RustRight') : 'D:\\.rustright') : controlRoot);
  return Object.freeze({ controlRoot, dataRoot, gateRoot, legacyRoot, buildControl: paths.join(dataRoot, buildLeaf), runtimeCurrent: paths.join(controlRoot, 'runtime'), runtimeRoot, liveRuntime: paths.join(runtimeRoot, 'runtime'),
    configPath: paths.join(controlRoot, 'config.json'), socket: platform === 'win32' ? null : paths.join(controlRoot, 'broker.sock'),
    logs: paths.join(controlRoot, 'logs'), agentBin: platform === 'win32' ? paths.join(dataRoot, 'agent-bin') : paths.join(controlRoot, 'agent-bin'),
    sharedAgentBin: paths.join(dataRoot, 'agent-bin'), forwardedAgentBin: paths.join(gateRoot, 'agent-bin'),
    agentPolicy: paths.join(controlRoot, 'agent-policy'), ownershipInstall: paths.join(controlRoot, 'ownership-install'),
    signingAgent: platform === 'darwin' ? paths.join(home, 'Library', 'Application Support', 'Orthic Labs', 'shared', 'signing-agent')
      : paths.join(controlRoot, 'signing-agent') });
}

export const BUILD_DIR = 'build-control';
export const LEGACY_BUILD_DIR = 'rightkit-build-control';

export function detectLayout(options = {}) {
  const { isDir = (dir) => { try { return statSync(dir).isDirectory(); } catch { return false; } }, ...rest } = options;
  const paths = (rest.platform ?? process.platform) === 'win32' ? win32 : posix;
  const current = resolveManagedRoots({ ...rest, layout: 'rustright' });
  if (isDir(paths.join(current.dataRoot, BUILD_DIR))) return 'rustright';
  const previous = resolveManagedRoots({ ...rest, layout: 'legacy' });
  return isDir(paths.join(previous.dataRoot, LEGACY_BUILD_DIR)) ? 'legacy' : 'rustright';
}

export function gateRunsRoot({ env = process.env, platform = process.platform, home = homedir() } = {}) {
  if (env.RIGHTKIT_SCRATCH_ROOT) return env.RIGHTKIT_SCRATCH_ROOT;
  return (platform === 'win32' ? win32 : posix).join(resolveManagedRoots({ env, platform, home }).gateRoot, 'runs');
}

export function managedControlCandidates(options = {}) {
  const platform = options.platform ?? process.platform;
  if (!['darwin', 'win32'].includes(platform)) {
    const env = options.env ?? process.env;
    return [...new Set([options.controlRoot, envNamed(env, 'CONTROL_ROOT'), options.dataRoot, envNamed(env, 'DATA_ROOT'), envNamed(env, 'MANAGED_ROOT'), envNamed(env, 'EXTERNAL_ROOT'), options.clientRoot].filter(Boolean))];
  }
  const current = resolveManagedRoots({ ...options, layout: 'rustright' });
  const previous = resolveManagedRoots({ ...options, layout: 'legacy' });
  const homeKnown = platform === 'win32' || Boolean(options.home ?? homedir());
  return [...new Set([current.controlRoot, current.dataRoot, options.clientRoot, homeKnown ? previous.controlRoot : undefined, previous.dataRoot, current.legacyRoot].filter(Boolean))];
}

export const CANONICAL_WINDOWS_PIPE = '\\\\.\\pipe\\rustright-broker';
export const LEGACY_WINDOWS_PIPE = '\\\\.\\pipe\\rightkit-build-control';

export function configuredWindowsPipe(roots, readFile = (file) => readFileSync(file, 'utf8')) {
  for (const root of roots) {
    let pipe;
    try { pipe = JSON.parse(readFile(win32.join(root, 'config.json')))?.windowsPipe; } catch { continue; }
    if (typeof pipe !== 'string' || !pipe.startsWith('\\\\.\\pipe\\')) continue;
    const name = pipe.slice('\\\\.\\pipe\\'.length);
    if (!name || /[\\/]/.test(name)) continue;
    return pipe.toLowerCase() === LEGACY_WINDOWS_PIPE.toLowerCase() ? CANONICAL_WINDOWS_PIPE : pipe;
  }
  return undefined;
}

export function discoverBrokerSocket(env = process.env, { exists = existsSync, readFile, ...options } = {}) {
  const platform = options.platform ?? process.platform;
  const explicit = envNamed(env, 'BUILD_BROKER_SOCKET');
  if (explicit) return platform === 'win32' && explicit.toLowerCase() === LEGACY_WINDOWS_PIPE.toLowerCase() ? CANONICAL_WINDOWS_PIPE : explicit;
  const candidates = managedControlCandidates({ ...options, env });
  if (platform === 'win32') return configuredWindowsPipe(candidates, readFile) ?? CANONICAL_WINDOWS_PIPE;
  for (const root of candidates) {
    const socket = posix.join(root, 'broker.sock');
    if (exists(socket)) return socket;
  }
  return undefined;
}

const LINUX_DECLARATION = Object.freeze({ client: 'RIGHTKIT_LINUX_BROKER_CLIENT', socket: 'RIGHTKIT_LINUX_BROKER_SOCKET', sha256: 'RIGHTKIT_LINUX_BROKER_CLIENT_SHA256' });
const sha256OfFile = (file) => createHash('sha256').update(readFileSync(file)).digest('hex');
const declaredAbsolute = (value) => typeof value === 'string' && posix.isAbsolute(value) && !value.split('/').includes('..') && !value.includes('\0');

function declaredLinuxBrokerClient(env, exists, { realpath = (file) => realpathSync.native(file), digest = sha256OfFile } = {}) {
  const named = (name) => (typeof env?.[name] === 'string' ? env[name] : undefined);
  if (!Object.values(LINUX_DECLARATION).some((name) => named(name) !== undefined)) return undefined;
  const client = named(LINUX_DECLARATION.client); const socket = named(LINUX_DECLARATION.socket); const pinned = named(LINUX_DECLARATION.sha256);
  if (!declaredAbsolute(client) || !declaredAbsolute(socket) || !/^[0-9a-f]{64}$/i.test(pinned ?? '') || !exists(client)) return undefined;
  const real = (file) => { try { return realpath(file); } catch { return file; } };
  for (const other of ['RUSTRIGHT_BUILD_BROKER_SOCKET', 'RIGHTKIT_BUILD_BROKER_SOCKET']) {
    const value = named(other);
    if (value !== undefined && value !== '' && value !== socket && real(value) !== real(socket)) return undefined;
  }
  const resolved = real(client);
  try { if (digest(resolved).toLowerCase() !== pinned.toLowerCase()) return undefined; } catch { return undefined; }
  return resolved;
}

export function managedRuntimeClient(env = process.env, platform = process.platform, exists = existsSync, ops = {}) {
  if (platform !== 'darwin' && platform !== 'win32') return declaredLinuxBrokerClient(env, exists, ops);
  const paths = platform === 'win32' ? path.win32 : path.posix;
  const exe = platform === 'win32' ? 'rustright.exe' : 'rustright';
  const home = realHostPaths({ env, platform }).home;
  const roots = managedControlCandidates({ env, platform, home });
  const configured = resolveManagedRoots({ env, platform, home });
  const ordered = [paths.join(configured.liveRuntime, exe)];
  if (platform === 'win32') ordered.push(paths.join(resolveManagedRoots({ env, platform, home, windowsControlDefault: 'legacy' }).liveRuntime, exe));
  for (const root of roots) ordered.push(paths.join(root, 'runtime', exe));
  for (const root of roots) ordered.push(paths.join(root, 'runtime-current', exe));
  if (platform === 'darwin') {
    ordered.push(path.posix.join(home, 'Library', 'Application Support', 'RustRight', 'runtime', 'rustright'));
    ordered.push(path.posix.join(userInfo().homedir, 'Library', 'Application Support', 'RustRight', 'runtime', 'rustright'));
  } else {
    for (const root of roots) ordered.push(path.win32.join(path.win32.parse(root).root, '.rustright', 'runtime', 'rustright.exe'));
  }
  return ordered.find((client) => exists(client));
}
