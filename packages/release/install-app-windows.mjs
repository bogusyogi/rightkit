import nodeFs from "node:fs";
import path from "node:path";
import { createHash } from "node:crypto";
import { spawnSync } from "./background-process.mjs";
import { previousPathOf } from "./in-place-install.mjs";

export class InstallAppWindowsError extends Error {
  constructor(code, message) { super(message); this.name = "InstallAppWindowsError"; this.code = code; }
}

export function windowsInstallArguments(dest) {
  return ["/S", `/D=${dest}`];
}

const sha256 = (fs, file) => createHash("sha256").update(fs.readFileSync(file)).digest("hex");

const SEGMENT_BAD = /[<>:"|?*\0]/;

function normalizePayloadEntry(entry) {
  if (typeof entry !== "string" || !entry.trim()) throw new InstallAppWindowsError("usage", "a payload entry must be a non-empty relative file path");
  if (path.win32.isAbsolute(entry) || path.posix.isAbsolute(entry) || /^[A-Za-z]:/.test(entry)) throw new InstallAppWindowsError("usage", `payload entry ${JSON.stringify(entry)} must be relative to --dest, not absolute`);
  const segments = entry.split(/[\\/]/);
  if (segments.some((segment) => segment === "" || segment === "." || segment === ".." || SEGMENT_BAD.test(segment))) {
    throw new InstallAppWindowsError("usage", `payload entry ${JSON.stringify(entry)} must be a plain relative file path (no directories, wildcards, "..", or empty segments)`);
  }
  return segments.join("/");
}

export function resolvePayloadAllowlist({ exe, payload = [], payloadManifest = null }, { fs = nodeFs } = {}) {
  const declared = [...(Array.isArray(payload) ? payload : [payload])];
  if (payloadManifest) {
    let parsed;
    try { parsed = JSON.parse(String(fs.readFileSync(payloadManifest, "utf8"))); }
    catch (error) { throw new InstallAppWindowsError("usage", `--payload-manifest ${payloadManifest} cannot be read as JSON: ${error.message}`); }
    const files = Array.isArray(parsed) ? parsed : parsed?.files;
    if (!Array.isArray(files)) throw new InstallAppWindowsError("usage", `--payload-manifest ${payloadManifest} must be a JSON array of relative files, or { "files": [...] }`);
    declared.push(...files);
  }
  const normalized = [...new Set([exe, ...declared].map(normalizePayloadEntry))];
  const lower = new Set();
  for (const entry of normalized) {
    if (lower.has(entry.toLowerCase())) throw new InstallAppWindowsError("usage", `payload entry ${JSON.stringify(entry)} is listed twice (Windows paths are case-insensitive)`);
    lower.add(entry.toLowerCase());
  }
  return normalized.sort();
}

export function installAppWindows(opts, { platform = process.platform, fs = nodeFs, run = spawnSync, event = () => {} } = {}) {
  if (platform !== "win32") throw new InstallAppWindowsError("unsupported", `the Windows installer mode runs on win32, not ${platform}`);
  const { installer, dest, exe } = opts;
  if (!installer || !path.win32.isAbsolute(installer)) throw new InstallAppWindowsError("usage", "--installer must be an absolute path to the NSIS setup executable");
  if (!dest || !path.win32.isAbsolute(dest) || path.win32.parse(dest).root === dest) throw new InstallAppWindowsError("usage", "--dest must be the fixed absolute install folder, not a drive root");
  if (!exe || exe !== path.win32.basename(exe)) throw new InstallAppWindowsError("usage", "--exe must be the bare executable name inside --dest");
  if (!fs.existsSync(installer)) throw new InstallAppWindowsError("installer-missing", `installer not found: ${installer}`);
  const allowlist = resolvePayloadAllowlist({ exe, payload: opts.payload, payloadManifest: opts.payloadManifest }, { fs });
  const previous = previousPathOf(dest);
  const installed = path.win32.join(dest, exe);
  const hadInstall = fs.existsSync(dest);
  const inDest = (relative) => path.win32.join(dest, ...relative.split("/"));
  const inPrevious = (relative) => path.win32.join(previous, ...relative.split("/"));
  const isFile = (file) => { try { return (fs.lstatSync ?? fs.statSync).call(fs, file).isFile(); } catch { return false; } };
  const assertNoLinks = (relative) => {
    const lstat = fs.lstatSync ?? fs.statSync;
    let current = dest;
    for (const segment of [null, ...relative.split("/")]) {
      if (segment !== null) current = path.win32.join(current, segment);
      let stat;
      try { stat = lstat.call(fs, current); } catch { return; }
      if (stat.isSymbolicLink?.() || stat.isReparsePoint?.()) throw new InstallAppWindowsError("usage", `${current} is a symlink or junction; refusing to back up, restore or remove payload entry ${relative} through it`);
    }
  };
  event("start", { installer, dest, replacing: hadInstall, payloadFiles: allowlist.length });

  const backedUp = [];
  const absentBefore = [];
  let backupMade = false;
  if (hadInstall && allowlist.length > 0) {
    for (const relative of allowlist) {
      const file = inDest(relative);
      assertNoLinks(relative);
      if (!fs.existsSync(file)) { absentBefore.push(relative); continue; }
      if (!isFile(file)) throw new InstallAppWindowsError("usage", `payload entry ${relative} is not a regular file in ${dest}; refusing to back it up or roll it back`);
      backedUp.push(relative);
    }
    fs.rmSync(previous, { recursive: true, force: true });
    for (const relative of backedUp) {
      fs.mkdirSync(path.win32.dirname(inPrevious(relative)), { recursive: true });
      fs.copyFileSync(inDest(relative), inPrevious(relative));
    }
    backupMade = true;
    event("previous-parked", { previous, files: backedUp.length, payloadOnly: true, transient: true });
  }
  const cleanupPrevious = () => {
    try {
      if (backupMade) { fs.rmSync(previous, { recursive: true, force: true }); return; }
      for (const relative of allowlist) {
        const file = inPrevious(relative);
        if (fs.existsSync(file) && isFile(file)) fs.rmSync(file, { force: true });
      }
      try { fs.rmdirSync(previous); } catch {  }
    } catch {  }
  };
  const restoreFailures = [];
  const restore = () => {
    if (!backupMade) return false;
    for (const relative of backedUp) {
      try {
        assertNoLinks(relative);
        fs.mkdirSync(path.win32.dirname(inDest(relative)), { recursive: true });
        fs.copyFileSync(inPrevious(relative), inDest(relative));
      } catch (error) { restoreFailures.push(`${relative}: ${error.message}`); }
    }
    for (const relative of absentBefore) {
      try {
        assertNoLinks(relative);
        const file = inDest(relative);
        if (fs.existsSync(file) && isFile(file)) fs.rmSync(file, { force: true });
      } catch (error) { restoreFailures.push(`${relative}: ${error.message}`); }
    }
    return true;
  };
  const failureNote = () => (restoreFailures.length ? `; ROLLBACK INCOMPLETE, ${restoreFailures.length} file(s) failed: ${restoreFailures.join(" | ")}` : "");
  const noRollback = "nothing was installed before, so nothing was rolled back and no other file in the install folder was touched";
  // The exe as it was, so an installer that exits 0 yet replaced nothing is refused instead of reported as "replaced".
  // NSIS keeps the build-time mtime, so a same-build reinstall leaves bytes and mtime equal; NTFS change time (ctime) still moves on any write.
  const stamp = () => { const st = fs.statSync(installed); return { sha256: sha256(fs, installed), mtimeMs: st.mtimeMs, ctimeMs: st.ctimeMs }; };
  const before = fs.existsSync(installed) ? stamp() : null;
  const result = run(installer, windowsInstallArguments(dest), { stdio: "inherit", windowsHide: true, shell: false });
  if (result.status !== 0) {
    const restored = restore();
    cleanupPrevious();
    throw new InstallAppWindowsError("installer-failed", `installer exited ${result.status ?? "abnormally"}${result.error ? `: ${result.error.message}` : ""}; ${restored ? `restored the ${backedUp.length} payload file(s) of ${dest} from the transient backup (now deleted); no other file was touched` : noRollback}${failureNote()}; reinstall from the release installer if the app does not launch`);
  }
  if (!fs.existsSync(installed) || fs.statSync(installed).size === 0) {
    const restored = restore();
    cleanupPrevious();
    throw new InstallAppWindowsError("path-changed", `the installer did not place ${exe} at the fixed path ${installed}; ${restored ? `restored the ${backedUp.length} payload file(s) from the transient backup (now deleted); no other file was touched` : noRollback}${failureNote()}; reinstall from the release installer if the app does not launch`);
  }
  const after = stamp();
  if (before && before.sha256 === after.sha256 && before.mtimeMs === after.mtimeMs && before.ctimeMs === after.ctimeMs) {
    const restored = restore();
    cleanupPrevious();
    throw new InstallAppWindowsError("installer-noop", `the installer exited 0 but left ${installed} untouched (same bytes, modified and change times): nothing was installed. A running ${exe} holding its files, or an installer that relaunched itself and returned early, does this; ${restored ? `restored the ${backedUp.length} payload file(s) from the transient backup (now deleted)` : noRollback}${failureNote()}; close the app and rerun`);
  }
  cleanupPrevious();
  event("replaced", { installed, previous: null, sha256: after.sha256, ...(before ? { previousSha256: before.sha256 } : {}), ...(before && before.sha256 === after.sha256 ? { sameBytes: true } : {}) });
  return { ok: true, installed, previous: null };
}
