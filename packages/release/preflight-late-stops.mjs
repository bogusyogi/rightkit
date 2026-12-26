import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { cargoIndexUrl, cargoIndexVersionState } from "./cargo-registry-readback.mjs";
import { detectMacSigningSession } from "./macos-signing-session.mjs";
import { stripOwnLockRecords } from "./source-gate.mjs";
import { signingAgentStatus } from "./signing-agent-install.mjs";

// The causes that stopped app releases late, asked before anything is built or uploaded. Each question goes through the client or
// the function that the publication itself uses, and is a read. A question that gets no answer within QUESTION_LIMIT_MS is "not
// checked", said as a warning, never as a pass. The questions run side by side.

const ok = (name, detail) => ({ name, status: "ok", detail });
const warn = (name, detail, fix = null) => ({ name, status: "warn", detail, fix });
const fail = (name, detail, fix = null) => ({ name, status: "fail", detail, fix });

// The one time limit of every question of preflight, in one place: each registry GET, each store request and each git or
// signing-agent read ends at this time, and a question still running at it is reported as not checked.
export const QUESTION_LIMIT_MS = 15_000;

// npm: a version written alone is an exact pin. Cargo: only "=x" is an exact pin; a bare "x" is a caret requirement.
const NPM_EXACT = /^=?\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/;
const CARGO_EXACT = /^=\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/;
const DEP_SECTION = /^\[(?:[^\]]*\.)?(?:dependencies|build-dependencies|dev-dependencies)(?:\.([A-Za-z0-9_-]+))?\]$/;
const NPM_FIELDS = ["dependencies", "devDependencies", "optionalDependencies"];

// Every Cargo dependency of the manifest with the version it declares (null when it declares none, e.g. a path or git source).
export function cargoDependencies(cargoToml) {
  const deps = [];
  let section = "";
  let sectionName = null;
  for (const raw of String(cargoToml ?? "").split(/\r?\n/)) {
    const line = raw.replace(/\s+#.*$/, "").trim();
    if (line.startsWith("[")) {
      section = line;
      sectionName = DEP_SECTION.exec(line)?.[1] ?? null;
      if (sectionName) deps.push({ name: sectionName, version: null });
      continue;
    }
    if (!section || !DEP_SECTION.test(section)) continue;
    if (sectionName) {
      const version = /^version\s*=\s*"([^"]+)"/.exec(line);
      if (version && deps.at(-1)?.name === sectionName) deps.at(-1).version = version[1];
      continue;
    }
    const entry = /^([A-Za-z0-9_-]+)\s*=\s*(?:\{[^}]*?\bversion\s*=\s*)?"([^"]+)"/.exec(line);
    if (entry) deps.push({ name: entry[1], version: entry[2] });
  }
  return deps;
}

function npmDependencies(packageJson) {
  let parsed = {};
  try { parsed = JSON.parse(packageJson); } catch { parsed = {}; }
  return NPM_FIELDS.flatMap((field) => Object.entries(parsed[field] ?? {}).map(([name, range]) => ({ name, range })));
}

// Exact pins of the app: package.json dependencies written as one version, and Cargo dependencies written as "=x".
export function exactPins({ packageJson = null, cargoToml = null } = {}) {
  const pins = [];
  if (packageJson) {
    for (const { name, range } of npmDependencies(packageJson)) {
      if (typeof range === "string" && NPM_EXACT.test(range)) pins.push({ file: "package.json", ecosystem: "npm", name, version: range.replace(/^=/, "") });
    }
  }
  for (const dep of cargoDependencies(cargoToml)) {
    if (dep.version && CARGO_EXACT.test(dep.version)) pins.push({ file: "Cargo.toml", ecosystem: "cargo", name: dep.name, version: dep.version.slice(1) });
  }
  return pins;
}

// The registry versions in a Cargo.lock: packages from a registry (a path or git package is the app's own source, not asked).
export function cargoLockPackages(text) {
  return String(text ?? "").split(/^\[\[package\]\]\s*$/m).slice(1).map((block) => ({
    name: /^name = "([^"]+)"/m.exec(block)?.[1],
    version: /^version = "([^"]+)"/m.exec(block)?.[1],
    registry: /^source = "registry\+/m.test(block),
  })).filter((pkg) => pkg.name && pkg.version && pkg.registry);
}

// The versions the root importer of a pnpm lock resolves for the app's own dependencies (not the transitive ones).
export function pnpmDirectVersions(text) {
  const out = new Map();
  let inImporters = false;
  let inRoot = false;
  let section = null;
  let name = null;
  for (const raw of String(text ?? "").split("\n")) {
    const line = raw.replace(/\r$/, "");
    if (/^\S/.test(line)) { inImporters = line === "importers:"; inRoot = false; section = null; continue; }
    if (!inImporters) continue;
    if (/^  \S/.test(line)) { inRoot = line === "  .:"; section = null; continue; }
    if (!inRoot) continue;
    if (/^    \S/.test(line)) { section = /^    (dependencies|devDependencies|optionalDependencies):$/.exec(line)?.[1] ?? null; name = null; continue; }
    if (!section) continue;
    const dep = /^      '?(.+?)'?:$/.exec(line);
    if (dep) { name = dep[1]; continue; }
    const version = /^        version: (.+)$/.exec(line);
    if (version && name) {
      out.set(name, version[1].replace(/\(.*$/, "").trim().replace(/^'|'$/g, ""));
      name = null;
    }
  }
  return out;
}

// The locked versions of the app's own direct dependencies: what a release installs, from its lock files.
export function lockedVersions({ cargoLocks = [], pnpmLock = null, declared }) {
  const out = [];
  for (const { file, text } of cargoLocks) {
    for (const pkg of cargoLockPackages(text)) if (declared.cargo.has(pkg.name)) out.push({ file, ecosystem: "cargo", name: pkg.name, version: pkg.version });
  }
  if (pnpmLock) {
    for (const [name, version] of pnpmDirectVersions(pnpmLock)) if (declared.npm.has(name)) out.push({ file: "pnpm-lock.yaml", ecosystem: "npm", name, version });
  }
  return out;
}

// The registry's answer about one version, from a GET: "live", "yanked" or "missing". Throws when no answer comes.
export async function pinState(pin, httpGet) {
  if (pin.ecosystem === "cargo") {
    const response = await httpGet(cargoIndexUrl(pin.name), { timeoutMs: QUESTION_LIMIT_MS });
    if (response.status === 404) return "missing";
    if (response.status !== 200) throw new Error(`the crate index answered HTTP ${response.status}`);
    return cargoIndexVersionState(response.body, pin.version);
  }
  const response = await httpGet(`https://registry.npmjs.org/${encodeURIComponent(pin.name)}/${pin.version}`, { timeoutMs: QUESTION_LIMIT_MS });
  if (response.status === 404) return "missing";
  if (response.status === 200) return "live";
  throw new Error(`the npm registry answered HTTP ${response.status}`);
}

// Every version asked: live, yanked (the lock file still builds with it, a new resolution cannot take it), missing, or unknown.
export async function checkPins(pins, httpGet) {
  const result = { live: [], yanked: [], missing: [], unknown: [] };
  await Promise.all(pins.map(async (pin) => {
    try {
      const state = await pinState(pin, httpGet);
      if (state === "live") result.live.push(pin);
      else if (state === "yanked") result.yanked.push({ pin, reason: "yanked: the lock file still builds with it, a new resolution cannot take it" });
      else result.missing.push({ pin, reason: "no registry has it" });
    } catch (error) {
      result.unknown.push({ pin, reason: error instanceof Error ? error.message : String(error) });
    }
  }));
  return result;
}

// The size of the last sealed release of this app: the newest sealed folder, every file in it.
export function lastSealedBytes({ sealedDir, app, exists = existsSync, list = readdirSync, stat = statSync }) {
  if (!exists(sealedDir)) return null;
  let folders;
  try { folders = list(sealedDir).filter((entry) => entry.startsWith(`${app}-`)); }
  catch { return null; }
  if (!folders.length) return null;
  const newest = folders.map((entry) => ({ entry, mtime: stat(path.join(sealedDir, entry)).mtimeMs })).sort((a, b) => b.mtime - a.mtime)[0];
  const total = (dir) => list(dir, { withFileTypes: true }).reduce((sum, item) => {
    const full = path.join(dir, item.name);
    return sum + (item.isDirectory() ? total(full) : stat(full).size);
  }, 0);
  try { return total(path.join(sealedDir, newest.entry)); }
  catch { return null; }
}

// Free space must cover twice the last release: a release copies, packages and signs what it sealed before.
export const DISK_HEADROOM_FACTOR = 2;

export function diskAgainstLastRelease({ freeGb, lastBytes }) {
  if (freeGb === null || freeGb === undefined) return warn("disk-release", "free disk space could not be read; the size of the last release is not compared", null);
  if (!lastBytes) return ok("disk-release", `${freeGb.toFixed(1)}GB free; no sealed release of this app on record to compare with`);
  const needGb = (lastBytes * DISK_HEADROOM_FACTOR) / 1024 ** 3;
  if (freeGb < needGb) {
    return fail("disk-release", `${freeGb.toFixed(1)}GB free, but the last release was ${(lastBytes / 1024 ** 3).toFixed(2)}GB and needs ${needGb.toFixed(1)}GB`, "free space on the build drive before the release starts");
  }
  return ok("disk-release", `${freeGb.toFixed(1)}GB free, the last release needs ${needGb.toFixed(1)}GB`);
}

// Tools that the release runs by name, looked up on PATH without running them.
export const REQUIRED_TOOLS = Object.freeze({
  mac: ["xcrun", "codesign", "hdiutil", "ditto"],
  win: ["powershell"],
});

export function toolOnPath(name, { env = process.env, platform = process.platform, exists = existsSync } = {}) {
  const dirs = String(env.PATH ?? env.Path ?? "").split(platform === "win32" ? ";" : ":").filter(Boolean);
  const names = platform === "win32" ? [name, `${name}.exe`] : [name];
  return dirs.some((dir) => names.some((candidate) => exists(path.join(dir, candidate))));
}

export function missingTools(platform, onPath) {
  return (REQUIRED_TOOLS[platform] ?? []).filter((tool) => !onPath(tool));
}

// Untracked and changed files of the checkout that the source gate would refuse. The gate's own list decides what is not source
// (its lock records, Legion's state, the AGENTS.md the workspace generates); the release's own state folder is not the app's source.
export function checkoutProblems(porcelain) {
  return stripOwnLockRecords(String(porcelain)).split("\0").filter(Boolean).map((entry) => entry.slice(3))
    .filter((file) => !file.startsWith(".right-release/"));
}

export function gitPorcelain(repoRoot) {
  const result = spawnSync("git", ["-C", repoRoot, "status", "--porcelain", "-z", "--untracked-files=all"], { encoding: "utf8", windowsHide: true, timeout: QUESTION_LIMIT_MS });
  return result.status === 0 ? String(result.stdout ?? "") : null;
}

// The default GET: the publication's own fetch, with a time limit, redirects refused and the body read in full.
export function defaultHttpGet(fetchImpl = fetch) {
  return async (url, { timeoutMs = QUESTION_LIMIT_MS } = {}) => {
    const response = await fetchImpl(url, { method: "GET", redirect: "error", cache: "no-store", headers: { accept: "*/*", "user-agent": "rightkit-release" }, signal: AbortSignal.timeout(timeoutMs) });
    return { status: response.status, body: await response.text() };
  };
}

// A read-only question of the app's own prefix in the store, through the same signed client the publication uses. It proves that the
// key may list the app's installers; it does not prove the right to write, which the store offers no harmless question for.
export const STORE_QUESTION = Object.freeze({ bucket: "rightapps-downloads", folders: { mac: "mac", win: "windows" } });

export function storePrefix(app, platform) {
  return `${app}/installers/${STORE_QUESTION.folders[platform]}/`;
}

// One question, ended at QUESTION_LIMIT_MS: its checks, or "not checked" for each of its names when it does not answer in time.
async function limited(names, ask, limitMs = QUESTION_LIMIT_MS) {
  let timer;
  const late = new Promise((resolve) => {
    timer = setTimeout(() => resolve(names.map((name) => warn(name, `not checked, no answer within ${limitMs / 1000} s`, null))), limitMs);
  });
  const answered = Promise.resolve().then(ask).catch((error) => names.map((name) => warn(name, `not checked: ${error instanceof Error ? error.message : String(error)}`, null)));
  try { return await Promise.race([answered, late]); }
  finally { clearTimeout(timer); }
}

// The store questions: the key may list the app's own installers, and the other system of this version came from the same commit.
// The other-system check is the publication's own function, asked for each tier, since the tier is chosen at upload.
async function storeQuestions({ app, platform, version, commit, credentials, fetchImpl }) {
  const { listObjectsUnder } = await import("./r2-s3-multipart.mjs");
  const where = `${STORE_QUESTION.bucket}/${storePrefix(app, platform)}`;
  let creds;
  let count;
  try {
    creds = await credentials();
    count = await listObjectsUnder({ bucket: STORE_QUESTION.bucket, prefix: storePrefix(app, platform), credentials: creds, fetchImpl });
  } catch (error) {
    const status = error?.status ?? /HTTP (\d{3})/.exec(String(error?.message ?? ""))?.[1];
    if (/^(401|403)$/.test(String(status ?? ""))) {
      return [fail("upload-key", `the store refused the read of ${where} with HTTP ${status}; the key has no right the store accepts`, "ask the store owner for a key with the right to publish this app")];
    }
    return [warn("upload-key", `not checked, no answer from the store for ${where}: ${error instanceof Error ? error.message : String(error)}`, null)];
  }
  const upload = ok("upload-key", `the store answered a list of ${where} (${count} key(s) shown, at most one asked). This shows that the key may list this app's installers; it does not show that the key may write, and the RightApps release token is not asked (its only route registers)`);
  if (!commit || !STORE_QUESTION.folders[platform]) return [upload];
  const { publicationStore, storeArea, TIER_BUCKET } = await import("./r2-publication-store.mjs");
  const { checkOtherSystemCommit } = await import("./r2-publication.mjs");
  const notes = [];
  let matched = null;
  for (const tier of Object.keys(TIER_BUCKET)) {
    const lines = [];
    const store = publicationStore({ app, tier, bucket: TIER_BUCKET[tier], version, objects: [], route: null }, { dryRun: false, credentials: creds, releaseToken: null, fetchImpl, commit });
    try {
      const result = await checkOtherSystemCommit({ store, commit, platform, version, warn: (line) => lines.push(`${tier}: ${line}`) });
      if (result.checked) matched = tier;
      else notes.push(...lines);
    } catch (error) {
      return [upload, fail("other-system-commit", `${error.message} (${tier}, ${TIER_BUCKET[tier]}/${app}/${storeArea(tier)})`, "release from the commit the other system was built from")];
    }
  }
  return [upload, matched
    ? ok("other-system-commit", `the other system of ${version} is from this commit (${matched})`)
    : warn("other-system-commit", `not checked: ${notes.join("; ") || "the store holds no other system of this version"}`, null)];
}

// The signing agent is asked only where this session signs through it (the same test the signing step runs).
async function signingAgentQuestion(deps) {
  const session = deps.signingSession ? deps.signingSession() : detectMacSigningSession({ env: deps.env ?? process.env });
  if (!session.guiRunner) return [ok("signing-agent", `this session signs in place (${session.reason}); the signing agent is not used by this release, so it is not asked`)];
  const status = deps.signingAgent ? await deps.signingAgent() : signingAgentStatus();
  if (status?.running) return [ok("signing-agent", `this session signs through the signing agent (${session.reason}); the agent answers its health request`)];
  // Loaded but silent is busy (a notarization or a signing is its work) or starting: not a fault, so it is a warning. Not loaded is a fault.
  if (status?.loaded) return [warn("signing-agent", `this session signs through the signing agent (${session.reason}); the agent is loaded but did not answer its health request in time (busy with its work, or starting); not checked, not a stop`, null)];
  return [fail("signing-agent", `this session signs through the signing agent (${session.reason}); the agent is not loaded${status?.code ? ` (${status.code})` : ""}`, "install and start it: right-release signing-agent install; check it with right-release signing-agent status")];
}

// The pins question: exact pins, the lock files' versions of the app's direct dependencies, and the registry's answer for each.
async function pinsQuestion({ appRoot, read, httpGet }) {
  const packageJson = read(path.join(appRoot, "package.json"));
  const cargoToml = [read(path.join(appRoot, "Cargo.toml")), read(path.join(appRoot, "src-tauri", "Cargo.toml"))].filter(Boolean).join("\n");
  const pins = exactPins({ packageJson, cargoToml });
  const declared = {
    npm: new Set(packageJson ? npmDependencies(packageJson).map((dep) => dep.name) : []),
    cargo: new Set(cargoDependencies(cargoToml).map((dep) => dep.name)),
  };
  const cargoLocks = [path.join(appRoot, "Cargo.lock"), path.join(appRoot, "src-tauri", "Cargo.lock")]
    .map((file) => ({ file: path.basename(path.dirname(file)) === "src-tauri" ? "src-tauri/Cargo.lock" : "Cargo.lock", text: read(file) }))
    .filter((lock) => lock.text !== null);
  const lock = lockedVersions({ cargoLocks, pnpmLock: read(path.join(appRoot, "pnpm-lock.yaml")), declared });
  const contradictions = pins.flatMap((pin) => {
    const locked = lock.filter((entry) => entry.ecosystem === pin.ecosystem && entry.name === pin.name);
    if (!locked.length || locked.some((entry) => entry.version === pin.version)) return [];
    return [`${pin.name} is pinned ${pin.version} in ${pin.file} but ${locked[0].file} has ${[...new Set(locked.map((entry) => entry.version))].join(", ")}`];
  });
  const wanted = new Map();
  for (const item of [...pins, ...lock]) {
    const key = `${item.ecosystem}:${item.name}@${item.version}`;
    if (!wanted.has(key)) wanted.set(key, item);
  }
  if (wanted.size === 0) return [ok("pins", "no exact pins and no locked dependencies to ask the registries about")];
  const answer = await checkPins([...wanted.values()], httpGet);
  const describe = ({ pin, reason }) => `${pin.name}@${pin.version} (${pin.file}): ${reason}`;
  if (answer.missing.length || contradictions.length) {
    const detail = [...contradictions, ...answer.missing.map(describe)].join("; ");
    // A lock that contradicts a pin is brought to the pin by an install (pnpm install; gate lock for Cargo.lock), then the lock is committed.
    const fix = contradictions.length
      ? "install so the lock matches the pin (pnpm install for package.json, gate lock for Cargo.lock), then commit the lock"
      : "publish that version first, or pin one the registry has";
    return [fail("pins", detail, fix)];
  }
  if (answer.yanked.length || answer.unknown.length) {
    const parts = [];
    if (answer.yanked.length) parts.push(answer.yanked.map(describe).join("; "));
    if (answer.unknown.length) parts.push(`${answer.unknown.length} version(s) not checked, no answer from the registry: ${answer.unknown.map(({ pin, reason }) => `${pin.name}@${pin.version} (${reason})`).join("; ")}`);
    return [warn("pins", parts.join("; "), null)];
  }
  return [ok("pins", `${answer.live.length} exact pin(s) and locked version(s) are live`)];
}

// One list of every late-stop cause for this release, so that one run names all of them. Questions that get no answer are warnings.
export async function lateStopChecks({
  appRoot, repoRoot = appRoot, platform, app = null, config = {}, sealedDir = null, freeGb = null, commit = null, publishing = false, deps = {},
}) {
  const { fetchImpl = fetch, exists = existsSync } = deps;
  const httpGet = deps.httpGet ?? defaultHttpGet(fetchImpl);
  // Every store request of this run is bounded by the same limit; the credentials are derived once and shared by the store questions.
  const bounded = (url, init = {}) => fetchImpl(url, { ...init, signal: AbortSignal.timeout(QUESTION_LIMIT_MS) });
  let credentialsPromise = null;
  const credentials = () => {
    credentialsPromise ??= (async () => {
      const { createCredentialStore, readKeychainSecret, resolveCloudflareApiToken } = await import("./protected-credentials.mjs");
      const { deriveR2S3Credentials } = await import("./r2-s3-multipart.mjs");
      // The keychain read is bounded here: a keychain window must not hold the preflight. The publishing step keeps its own, unbounded read.
      const keychain = createCredentialStore({ readKeychain: (args) => readKeychainSecret({ ...args, timeoutMs: QUESTION_LIMIT_MS }) });
      const token = deps.resolveToken ? deps.resolveToken() : resolveCloudflareApiToken({ required: true, credentialStore: keychain });
      return deriveR2S3Credentials(token, { fetchImpl: bounded });
    })();
    return credentialsPromise;
  };
  const read = (file) => { try { return readFileSync(file, "utf8"); } catch { return null; } };

  const questions = [];
  if (appRoot) questions.push([["pins"], () => pinsQuestion({ appRoot, read, httpGet })]);
  // The store and the token are asked only by a run that publishes; a build-only run reads no credential.
  if (publishing && (platform === "mac" || platform === "win")) {
    questions.push([["upload-key", "other-system-commit"], () => storeQuestions({ app, platform, version: config.version, commit, credentials, fetchImpl: bounded })]);
  }
  if (platform === "mac") questions.push([["signing-agent"], () => signingAgentQuestion(deps)]);
  questions.push([["tools"], () => {
    const probe = deps.onPath ?? ((name) => toolOnPath(name, { env: deps.env ?? process.env, exists }));
    const absent = missingTools(platform, probe);
    return [absent.length
      ? fail("tools", `not on PATH: ${absent.join(", ")}`, "install the missing tools; the release runs them by name")
      : ok("tools", `${(REQUIRED_TOOLS[platform] ?? []).length} tool(s) on PATH`)];
  }]);
  if (sealedDir !== null) {
    questions.push([["disk-release"], () => [diskAgainstLastRelease({ freeGb, lastBytes: lastSealedBytes({ sealedDir, app, exists }) })]]);
  }
  questions.push([["checkout"], () => {
    const status = typeof deps.porcelain === "function" ? deps.porcelain(repoRoot) : gitPorcelain(repoRoot);
    if (status === null || status === undefined) return [warn("checkout", "the checkout's state was not read in this run", null)];
    const files = checkoutProblems(status);
    return [files.length
      ? fail("checkout", `${files.length} untracked or changed file(s): ${files.slice(0, 10).join(", ")}`, "commit or park these files; the release refuses them at the source gate")
      : ok("checkout", "the checkout is clean")];
  }]);
  // The QA part is the release config's qa entry: the same entry the QA stage reads. Without it the release goes on; QA informs and stops nothing.
  questions.push([["qa"], () => [config.qa !== undefined && config.qa !== null
    ? ok("qa", "the release config has a qa part")
    : warn("qa", "no qa part in the release config: blocked, not a stop; the release goes on", null)]]);

  const limit = deps.limitMs ?? QUESTION_LIMIT_MS;
  const answers = await Promise.all(questions.map(([names, ask]) => limited(names, ask, limit)));
  return answers.flat();
}
