import { createHash } from "node:crypto";
import { closeSync, lstatSync, mkdirSync, mkdtempSync, openSync, readdirSync, readSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { realHostPaths } from "./managed-roots.mjs";
import { extractNsisEntry, listNsisPayload } from "./nsis-payload.mjs";

/**
 * Opt-in installed-QA mode `qa.installed.payloadCopy` (rightkit#1978). Instead of running the sealed NSIS installer (Windows) or
 * mounting the DMG outside the installed-apps roots (macOS), the sealed bytes are copied into a fresh per-run folder inside the real
 * per-user installed root (`%LOCALAPPDATA%\Programs`, `~/Applications`), where the runner may launch them. Nothing is registered, no
 * installer or uninstaller runs, no existing install, shortcut or launch entry is touched, and no app binary runs here.
 */

export const PAYLOAD_STAGE_PREFIX = "right-qa-payload-";
const MAX_MEMBERS = 20000;
const MAX_DEPTH = 32;
const MAX_STAGED_PATH = 240;
const HEX64 = /^[0-9a-f]{64}$/i;
const CONFIG_KEYS = ["winPrefix", "winExecutable", "macExecutable"];

export class PayloadCopyError extends Error {
  constructor(code, message) {
    super(message);
    this.name = "PayloadCopyError";
    this.code = code;
  }
}

const fail = (code, message) => { throw new PayloadCopyError(`INSTALLED_QA_PAYLOAD_${code}`, `installed QA payload copy: ${message}`); };
const fold = (value) => String(value).normalize("NFC").toLowerCase();
const lower = (value) => String(value).toLowerCase();
const sha256Hex = (bytes) => createHash("sha256").update(bytes).digest("hex");
const quoted = (value) => JSON.stringify(String(value));

function readHead(file, length) {
  const fd = openSync(file, "r");
  try {
    const buffer = Buffer.alloc(length);
    const read = readSync(fd, buffer, 0, length, 0);
    return buffer.subarray(0, read);
  } finally { closeSync(fd); }
}

function sha256Stream(file) {
  const hash = createHash("sha256");
  const fd = openSync(file, "r");
  try {
    const buffer = Buffer.allocUnsafe(1 << 20);
    for (;;) {
      const read = readSync(fd, buffer, 0, buffer.length, null);
      if (!read) break;
      hash.update(buffer.subarray(0, read));
    }
  } finally { closeSync(fd); }
  return hash.digest("hex");
}

// ---------------------------------------------------------------------------------------------------------------------------------
// Untrusted names. Every payload member name is data from the installer; a segment is used only after this check.
// ---------------------------------------------------------------------------------------------------------------------------------

const FORBIDDEN_CHARS = /[\u0000-\u001f\u007f<>:"/\\|?*\u200b-\u200f\u202a-\u202e\u2066-\u2069\ufeff\ufffe\uffff]/;
const RESERVED_DEVICE = /^(?:con|prn|aux|nul|conin\$|conout\$|clock\$|com[1-9\u00b9\u00b2\u00b3]|lpt[1-9\u00b9\u00b2\u00b3])$/i;

/** Why `segment` cannot be one path segment on every host (Windows rules are the strictest), or null when it can. */
export function unsafeSegmentReason(segment) {
  if (typeof segment !== "string" || segment === "") return "an empty path segment";
  if (segment === "." || segment === "..") return "a dot segment";
  if (segment.length > 255) return "a segment over 255 characters";
  if (typeof segment.isWellFormed === "function" && !segment.isWellFormed()) return "an ill-formed Unicode segment";
  if (FORBIDDEN_CHARS.test(segment)) return "a forbidden character (separator, drive or stream colon, wildcard, control or bidirectional character)";
  if (segment.startsWith("@")) return "a leading @ (a 7-Zip list file)";
  if (/^\s|[\s.]$/.test(segment)) return "a leading space or a trailing space or dot";
  if (RESERVED_DEVICE.test(segment.split(".")[0])) return "a reserved Windows device name";
  return null;
}

function assertSegments(segments, what) {
  for (const segment of segments) {
    const reason = unsafeSegmentReason(segment);
    if (reason) fail("CONFIG", `${what} has ${reason}`);
  }
}

const isPlain = (value) => Boolean(value) && typeof value === "object" && !Array.isArray(value) && [Object.prototype, null].includes(Object.getPrototypeOf(value));
const PARSED = new WeakSet();

/**
 * The validated `qa.installed.payloadCopy` option, or null when the release config does not ask for it. The keys are fixed and
 * nothing else is accepted: `winPrefix` (an NSIS member prefix, `$INSTDIR` or `$INSTDIR.new` plus optional folders),
 * `winExecutable` (one `.exe` file name directly under that prefix) and `macExecutable` (a path inside the app bundle that starts
 * at `Contents`). It cannot be combined with `installDir`, and no other `installed` key is accepted beside it.
 */
export function parsePayloadCopyConfig(installed) {
  if (!isPlain(installed) || !Object.hasOwn(installed, "payloadCopy")) return null;
  const others = Object.keys(installed).filter((key) => key !== "payloadCopy");
  if (others.length) fail("CONFIG", `qa.installed.payloadCopy accepts no other qa.installed key (found ${others.map(quoted).join(", ")}); the copy goes only to a per-run folder in the per-user installed root`);
  const raw = installed.payloadCopy;
  if (!isPlain(raw)) fail("CONFIG", "qa.installed.payloadCopy must be an object { winPrefix?, winExecutable?, macExecutable? }");
  const unknown = Object.keys(raw).filter((key) => !CONFIG_KEYS.includes(key));
  if (unknown.length) fail("CONFIG", `qa.installed.payloadCopy has unknown keys ${unknown.map(quoted).join(", ")}`);
  for (const key of Object.keys(raw)) if (typeof raw[key] !== "string" || raw[key] !== raw[key].trim() || !raw[key]) fail("CONFIG", `qa.installed.payloadCopy.${key} must be a non-empty string without surrounding spaces`);
  const parsed = { winPrefix: null, winExecutable: null, macExecutable: null };
  if (raw.winPrefix !== undefined) {
    if (raw.winPrefix.includes("\\") && raw.winPrefix.includes("/")) fail("CONFIG", "qa.installed.payloadCopy.winPrefix mixes separators");
    const segments = raw.winPrefix.split(/[\\/]/);
    if (!/^\$INSTDIR(?:\.[A-Za-z0-9]+)?$/.test(segments[0])) fail("CONFIG", `qa.installed.payloadCopy.winPrefix must start with $INSTDIR or $INSTDIR.<suffix>, got ${quoted(segments[0])}`);
    assertSegments(segments.slice(1), "qa.installed.payloadCopy.winPrefix");
    parsed.winPrefix = Object.freeze(segments);
  }
  if (raw.winExecutable !== undefined) {
    assertSegments([raw.winExecutable], "qa.installed.payloadCopy.winExecutable");
    if (!lower(raw.winExecutable).endsWith(".exe") || lower(raw.winExecutable) === "uninstall.exe") fail("CONFIG", "qa.installed.payloadCopy.winExecutable must be one .exe file name other than uninstall.exe");
    parsed.winExecutable = raw.winExecutable;
  }
  if (raw.macExecutable !== undefined) {
    if (raw.macExecutable.includes("\\")) fail("CONFIG", "qa.installed.payloadCopy.macExecutable must use / separators");
    const segments = raw.macExecutable.split("/");
    assertSegments(segments, "qa.installed.payloadCopy.macExecutable");
    if (segments.length < 3 || segments[0] !== "Contents") fail("CONFIG", "qa.installed.payloadCopy.macExecutable must be a file path inside the app bundle that starts at Contents/");
    parsed.macExecutable = Object.freeze(segments);
  }
  const result = Object.freeze(parsed);
  PARSED.add(result);
  return result;
}

/**
 * The payload members below `prefix` (segments), as `{ name, segments, key }`: `name` is the exact member name for extraction,
 * `segments` the safe path below the prefix and `key` its case- and normalization-folded form. A prefix matches on whole
 * segments only (`$INSTDIR.new/Helpers` never matches `$INSTDIR.new/Helpers2`). Any unsafe, ambiguous, duplicate or
 * case-colliding member of the subtree refuses the whole selection; members outside it are never looked at again.
 */
export function selectPayloadMembers(members, prefix) {
  const wanted = prefix.map(fold);
  const selected = [];
  const keys = new Set();
  for (const member of members ?? []) {
    const name = String(member?.name ?? "");
    const tokens = name.split(/[\\/]/);
    if (tokens.length <= wanted.length || !wanted.every((segment, index) => fold(tokens[index]) === segment)) continue;
    if (name.includes("\\") && name.includes("/")) fail("MEMBER", `payload member ${quoted(name)} mixes separators`);
    const segments = tokens.slice(wanted.length);
    if (segments.length > MAX_DEPTH) fail("MEMBER", `payload member ${quoted(name)} is nested deeper than ${MAX_DEPTH} folders`);
    for (const segment of segments) {
      const reason = unsafeSegmentReason(segment);
      if (reason) fail("MEMBER", `payload member ${quoted(name)} has ${reason}`);
    }
    const key = segments.map(fold).join("/");
    if (keys.has(key)) fail("MEMBER", `payload member ${quoted(name)} duplicates another member (same name or a case or normalization collision)`);
    keys.add(key);
    selected.push({ name, segments, key });
    if (selected.length > MAX_MEMBERS) fail("MEMBER", `the payload subtree has more than ${MAX_MEMBERS} members`);
  }
  const folders = new Set();
  for (const item of selected) for (let at = 1; at < item.segments.length; at += 1) folders.add(item.segments.slice(0, at).map(fold).join("/"));
  for (const item of selected) if (folders.has(item.key)) fail("MEMBER", `payload member ${quoted(item.name)} is both a file and a folder`);
  return selected;
}

// ---------------------------------------------------------------------------------------------------------------------------------
// Physical checks.
// ---------------------------------------------------------------------------------------------------------------------------------

/** `segments` below the real folder `realRoot`, walked one lstat at a time: real folders, no link or reparse point, a regular file at the end. */
function physicalFile(realRoot, segments, what) {
  let current = realRoot;
  segments.forEach((segment, index) => {
    current = path.join(current, segment);
    let stat;
    try { stat = lstatSync(current); } catch { fail("ENTRY", `${what}: ${current} does not exist`); }
    if (stat.isSymbolicLink()) fail("ENTRY", `${what}: ${current} is a link`);
    if (index === segments.length - 1 ? !stat.isFile() : !stat.isDirectory()) fail("ENTRY", `${what}: ${current} is not a ${index === segments.length - 1 ? "regular file" : "folder"}`);
  });
  const expected = path.join(realRoot, ...segments);
  if (realpathSync.native(current) !== expected) fail("ENTRY", `${what}: ${current} resolves outside the copied tree`);
  return current;
}

const MACHO_MAGIC = new Set(["feedface", "feedfacf", "cefaedfe", "cffaedfe", "cafebabe", "bebafeca", "cafebabf", "bfbafeca"]);

function assertBinary(file, kind, what) {
  const head = readHead(file, 4);
  const ok = kind === "win" ? head.length >= 2 && head[0] === 0x4d && head[1] === 0x5a : MACHO_MAGIC.has(head.toString("hex"));
  if (!ok) fail("ENTRY", `${what}: ${file} is not a ${kind === "win" ? "Windows" : "Mach-O"} executable`);
  if (kind === "mac" && process.platform !== "win32" && (lstatSync(file).mode & 0o111) === 0) fail("ENTRY", `${what}: ${file} is not executable`);
}

function assertSameHashes(sealed, installed, what) {
  const index = (list, label) => {
    const map = new Map();
    for (const item of list ?? []) {
      if (!item?.name || !HEX64.test(item.sha256 ?? "")) fail("HASH", `${label} lists a malformed executable entry`);
      if (map.has(item.name)) fail("HASH", `${label} lists ${item.name} twice`);
      map.set(item.name, item.sha256);
    }
    return map;
  };
  const left = index(sealed, "the sealed payload");
  const right = index(installed, what);
  if (!left.size) fail("HASH", "the sealed payload holds no executable");
  for (const [name, sha] of left) if (right.get(name) !== sha) fail("HASH", `${name} in ${what} is ${right.has(name) ? `sha256 ${right.get(name).slice(0, 16)}, not the sealed ${sha.slice(0, 16)}` : "missing"}`);
  for (const name of right.keys()) if (!left.has(name)) fail("HASH", `${name} in ${what} is not an executable of the sealed payload`);
}

function sealedInput(sealedDir, name, expectedSha256) {
  if (!HEX64.test(String(expectedSha256 ?? ""))) fail("HASH", `the sealed manifest has no sha256 for ${name}`);
  if (name !== path.win32.basename(name) || name !== path.posix.basename(name) || unsafeSegmentReason(name)) fail("CONFIG", `the sealed installer name ${quoted(name)} is not a plain file name`);
  const file = path.join(sealedDir, name);
  let stat;
  try { stat = lstatSync(file); } catch { fail("HASH", `the sealed installer ${file} does not exist`); }
  if (!stat.isFile()) fail("HASH", `the sealed installer ${file} is not a regular file`);
  const actual = sha256Stream(file);
  if (actual !== String(expectedSha256).toLowerCase()) fail("HASH", `the sealed installer ${name} changed after it was sealed: sha256 ${actual.slice(0, 16)}, sealed ${String(expectedSha256).slice(0, 16)}`);
  return file;
}

// ---------------------------------------------------------------------------------------------------------------------------------
// The per-run folder.
// ---------------------------------------------------------------------------------------------------------------------------------

/** The real per-user installed root: `%LOCALAPPDATA%\Programs` on Windows, `~/Applications` on macOS. */
export function installedRootFor({ platform, env, hostPlatform, tmpdir }) {
  const paths = realHostPaths({ env, platform: hostPlatform, tmp: tmpdir });
  const base = platform === "win" ? paths.localAppData : paths.home;
  if (typeof base !== "string" || !path.isAbsolute(base)) fail("STAGE", `the per-user ${platform === "win" ? "LOCALAPPDATA" : "home"} folder is not an absolute path`);
  return path.join(base, platform === "win" ? "Programs" : "Applications");
}

/** A fresh exclusive folder directly inside `root`; `remove` deletes only that folder, and only while it is still the folder made here. */
function makeStageRoot(root, log) {
  mkdirSync(root, { recursive: true });
  const rootStat = lstatSync(root);
  if (rootStat.isSymbolicLink() || !rootStat.isDirectory()) fail("STAGE", `${root} is not a plain folder`);
  const realRoot = realpathSync.native(root);
  const dir = mkdtempSync(path.join(root, PAYLOAD_STAGE_PREFIX));
  let done = false;
  const remove = () => {
    if (done) return;
    done = true;
    try {
      const stat = lstatSync(dir);
      if (stat.isSymbolicLink() || !stat.isDirectory() || !path.basename(dir).startsWith(PAYLOAD_STAGE_PREFIX) || path.dirname(realpathSync.native(dir)) !== realRoot) {
        log({ event: "installed-qa-payload-cleanup-skipped", dir });
        return;
      }
      rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
    } catch (error) {
      if (error?.code !== "ENOENT") log({ event: "installed-qa-payload-cleanup-failed", dir, message: String(error?.message ?? error) });
    }
  };
  let real;
  try {
    real = realpathSync.native(dir);
    if (path.dirname(real) !== realRoot) fail("STAGE", `${dir} does not resolve to a direct child of ${root}`);
  } catch (error) { remove(); throw error; }
  return { dir, real, remove };
}

// ---------------------------------------------------------------------------------------------------------------------------------
// Windows: the sealed NSIS installer's own payload members, never run.
// ---------------------------------------------------------------------------------------------------------------------------------

const defaultNsis = {
  list: (installer) => listNsisPayload(installer),
  extract: (installer, name, options) => extractNsisEntry(installer, name, options),
};

const isCoveredExe = (name) => lower(name).endsWith(".exe") && lower(name) !== "uninstall.exe";

function stageWindows({ installer, config, root, tmpdir, nsis, host, log }) {
  const members = selectPayloadMembers(nsis.list(installer), config.winPrefix);
  if (!members.length) fail("MEMBER", `the sealed installer has no payload under ${config.winPrefix.join("/")}`);
  const wanted = fold(config.winExecutable);
  const entries = members.filter((member) => member.segments.length === 1 && member.key === wanted);
  if (entries.length !== 1) fail("ENTRY", `the sealed installer holds ${entries.length} payload entries named ${config.winExecutable} directly under ${config.winPrefix.join("/")}; expected exactly one`);
  const stage = makeStageRoot(root, log);
  try {
    const appDir = path.join(stage.dir, "app");
    mkdirSync(appDir);
    const sealed = [];
    for (const member of members) {
      const target = path.join(appDir, ...member.segments);
      if (target.length > MAX_STAGED_PATH) fail("MEMBER", `the staged path of ${quoted(member.name)} is longer than ${MAX_STAGED_PATH} characters`);
      const { bytes } = nsis.extract(installer, member.name, { exactMember: true, tempRoot: tmpdir });
      if (!Buffer.isBuffer(bytes)) fail("MEMBER", `extracting ${quoted(member.name)} returned no bytes`);
      mkdirSync(path.dirname(target), { recursive: true });
      writeFileSync(target, bytes, { flag: "wx" });
      if (member.segments.length === 1 && isCoveredExe(member.segments[0])) sealed.push({ name: member.segments[0], sha256: sha256Hex(bytes) });
    }
    sealed.sort((left, right) => (left.name < right.name ? -1 : left.name > right.name ? 1 : 0));
    const realApp = realpathSync.native(appDir);
    if (realApp !== path.join(stage.real, "app")) fail("STAGE", `${appDir} does not resolve inside its own run folder`);
    const expected = new Set(members.map((member) => member.key));
    const seen = new Set();
    const walk = (dir, relative) => {
      for (const entry of readdirSync(dir)) {
        const full = path.join(dir, entry);
        const stat = lstatSync(full);
        const segments = [...relative, entry];
        if (stat.isSymbolicLink()) fail("ENTRY", `the staged tree holds a link: ${full}`);
        if (stat.isDirectory()) walk(full, segments);
        else if (stat.isFile() && expected.has(segments.map(fold).join("/"))) seen.add(segments.map(fold).join("/"));
        else fail("ENTRY", `the staged tree holds an unexpected entry: ${full}`);
      }
    };
    walk(appDir, []);
    if (seen.size !== expected.size) fail("ENTRY", `the staged tree holds ${seen.size} of the ${expected.size} payload files`);
    const candidateName = entries[0].segments[0];
    const candidate = path.join(appDir, candidateName);
    assertBinary(physicalFile(realApp, [candidateName], "the candidate executable"), "win", "the candidate executable");
    const hashExecutables = () => {
      physicalFile(realpathSync.native(appDir), [candidateName], "the candidate executable");
      return host.hashAppExecutables({ installedApp: candidate, installedDir: appDir, platform: "win" });
    };
    assertSameHashes(sealed, hashExecutables(), "the staged copy");
    log({ event: "installed-qa-payload-staged", platform: "win", dir: appDir, candidate: candidateName, executables: sealed.map((item) => item.name), members: members.length });
    return { kind: "nsis-payload", installedApp: candidate, installedDir: appDir, binary: candidate, sealed, hashExecutables, cleanup: stage.remove };
  } catch (error) { stage.remove(); throw error; }
}

// ---------------------------------------------------------------------------------------------------------------------------------
// macOS: the sealed DMG's app, mounted read-only, copied with ditto, never run.
// ---------------------------------------------------------------------------------------------------------------------------------

function macHashes(host, app, segments) {
  const file = physicalFile(realpathSync.native(app), segments, "the candidate executable");
  assertBinary(file, "mac", "the candidate executable");
  const covered = host.hashAppExecutables({ installedApp: app, installedDir: null, platform: "mac" });
  if (!covered.length) fail("HASH", `${app} holds no executable in Contents/MacOS`);
  if (new Set(covered.map((item) => fold(item.name))).size !== covered.length) fail("HASH", `${app} lists an executable twice (case collision)`);
  const name = segments.at(-1);
  const sha256 = sha256Stream(file);
  if (segments.length === 3 && segments[1] === "MacOS") {
    const hit = covered.find((item) => item.name === name);
    if (!hit || hit.sha256 !== sha256) fail("HASH", `${name} is not among the hashed Contents/MacOS executables of ${app}`);
    return covered;
  }
  if (covered.some((item) => fold(item.name) === fold(name))) fail("HASH", `the nested executable ${name} has the same name as a Contents/MacOS executable; its hash would be ambiguous`);
  return [...covered, { name, sha256 }].sort((left, right) => (left.name < right.name ? -1 : left.name > right.name ? 1 : 0));
}

function verifySignature(spawn, app, what) {
  const result = spawn("/usr/bin/codesign", ["--verify", "--deep", "--strict", app], { encoding: "utf8", windowsHide: true, maxBuffer: 16 * 1024 * 1024 });
  if (result?.status !== 0) fail("SIGNATURE", `codesign --verify --deep --strict failed for ${what} ${app}: ${`${result?.stderr ?? ""}${result?.stdout ?? ""}`.trim() || result?.error?.message || `exit ${result?.status}`}`);
}

function stageMac({ sealedDir, name, config, root, tmpdir, spawn, log, host }) {
  const stage = makeStageRoot(root, log);
  let mounted = null;
  const closeMount = () => { const open = mounted; mounted = null; open?.cleanup(); };
  try {
    mounted = host.mountDmg({ sealedDir, name, tmpdir, spawn, log });
    const source = mounted.installedApp;
    const appName = path.basename(String(source ?? ""));
    if (!appName.endsWith(".app") || unsafeSegmentReason(appName)) fail("ENTRY", `the sealed DMG app name ${quoted(appName)} is not a plain .app name`);
    verifySignature(spawn, source, "the sealed app");
    const sealed = macHashes(host, source, config.macExecutable);
    const target = path.join(stage.dir, appName);
    const copied = spawn("/usr/bin/ditto", [source, target], { encoding: "utf8", windowsHide: true, maxBuffer: 16 * 1024 * 1024 });
    if (copied?.status !== 0) fail("STAGE", `ditto failed for ${appName}: ${`${copied?.stderr ?? ""}${copied?.stdout ?? ""}`.trim() || copied?.error?.message || `exit ${copied?.status}`}`);
    closeMount();
    verifySignature(spawn, target, "the staged copy");
    const hashExecutables = () => macHashes(host, target, config.macExecutable);
    assertSameHashes(sealed, hashExecutables(), "the staged copy");
    const binary = path.join(target, ...config.macExecutable);
    log({ event: "installed-qa-payload-staged", platform: "mac", dir: stage.dir, app: target, candidate: config.macExecutable.join("/"), executables: sealed.map((item) => item.name) });
    return { kind: "dmg-payload", installedApp: target, installedDir: stage.dir, binary, sealed, hashExecutables, cleanup: () => { try { closeMount(); } finally { stage.remove(); } } };
  } catch (error) {
    try { closeMount(); } catch { /* the original error is the one to report */ }
    stage.remove();
    throw error;
  }
}

/**
 * Stages the sealed payload for installed QA and returns what `prepareInstalledArtifacts` returns for an opened artifact, plus
 * `sealed` (hashes of the sealed bytes taken independently of the copy) and `binary` (the exact candidate executable).
 * `payloadCopy` must come from `parsePayloadCopyConfig`.
 */
export function preparePayloadCopy({ sealedDir, name, artifactSha256, payloadCopy, platform, hostPlatform, tmpdir, env, spawn, log = () => {}, host, nsis = defaultNsis }) {
  if (!PARSED.has(payloadCopy)) fail("CONFIG", "the payload copy option did not come from parsePayloadCopyConfig");
  if (platform === "win" ? !payloadCopy.winPrefix || !payloadCopy.winExecutable : !payloadCopy.macExecutable) {
    fail("CONFIG", `qa.installed.payloadCopy has no ${platform === "win" ? "winPrefix and winExecutable" : "macExecutable"} for ${platform}`);
  }
  const installer = sealedInput(sealedDir, name, artifactSha256);
  const root = installedRootFor({ platform, env, hostPlatform, tmpdir });
  return platform === "win"
    ? stageWindows({ installer, config: payloadCopy, root, tmpdir, nsis, host, log })
    : stageMac({ sealedDir, name, config: payloadCopy, root, tmpdir, spawn, log, host });
}
