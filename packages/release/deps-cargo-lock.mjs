import { createHash } from "node:crypto";
import { existsSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { runCargoSync } from "./managed-cargo.mjs";
import { CARRIED_CARGO_MAP_ENV } from "./stage-seam.mjs";
import { CHECKOUT_ENV } from "./gate-stages.mjs";

export const LOCK_UPDATE_CODES = Object.freeze({
  ARGS: "RK_LOCK_UPDATE_ARGS",
  PIN: "RK_LOCK_UPDATE_PIN",
  SNAPSHOT: "RK_LOCK_UPDATE_SNAPSHOT",
  CHECKOUT: "RK_LOCK_UPDATE_CHECKOUT",
  NO_LOCK: "RK_LOCK_UPDATE_NO_LOCK",
  FAILED: "RK_LOCK_UPDATE_FAILED",
  OUTSIDE_LOCK: "RK_LOCK_UPDATE_OUTSIDE_LOCK",
});

export class CargoLockUpdateError extends Error {
  constructor(code, message) { super(message); this.name = "CargoLockUpdateError"; this.code = code; }
}

const USAGE = "usage: right-release deps --cargo-lock --manifest <Cargo.toml> (--refresh-workspace | --pin <crate>=<version> [--pin <crate>=<version>]...)";
const CRATE = /^[A-Za-z][A-Za-z0-9_-]*$/;
const SEMVER = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*)(?:\.(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*))*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/;

export function parsePins(values) {
  if (!Array.isArray(values) || values.length === 0) throw new CargoLockUpdateError(LOCK_UPDATE_CODES.ARGS, "at least one --pin <crate>=<version> is required");
  const seen = new Set();
  return values.map((raw) => {
    const text = String(raw);
    const eq = text.indexOf("=");
    const crate = eq < 0 ? "" : text.slice(0, eq);
    const version = eq < 0 ? "" : text.slice(eq + 1);
    if (!CRATE.test(crate)) throw new CargoLockUpdateError(LOCK_UPDATE_CODES.PIN, `--pin ${text}: ${JSON.stringify(crate)} is not a Cargo package name`);
    if (!SEMVER.test(version)) throw new CargoLockUpdateError(LOCK_UPDATE_CODES.PIN, `--pin ${text}: ${JSON.stringify(version)} is not a semantic version`);
    if (seen.has(crate)) throw new CargoLockUpdateError(LOCK_UPDATE_CODES.PIN, `--pin ${crate} is given more than once`);
    seen.add(crate);
    return { crate, version };
  });
}

export function cargoUpdateArgv({ manifest, crate, version }) {
  return ["update", "--manifest-path", manifest, "-p", crate, "--precise", version];
}

const real = (p) => { try { return realpathSync.native(p); } catch { return path.resolve(p); } };
const canonical = (p) => path.join(real(path.dirname(p)), path.basename(p));

function snapshotRefusal(env) {
  if (env?.[CHECKOUT_ENV]) return `${CHECKOUT_ENV} is set: this process runs inside a gate stage's snapshot`;
  if (env?.[CARRIED_CARGO_MAP_ENV]) return `${CARRIED_CARGO_MAP_ENV} is set: this process runs inside a gate stage's snapshot`;
  return null;
}

const gitRun = (args, cwd) => {
  const result = spawnSync("git", args, { cwd, encoding: "utf8", windowsHide: true });
  return { status: result.status, stdout: String(result.stdout ?? "") };
};

function primaryCheckoutProblem(ws, git) {
  const dir = git(["rev-parse", "--git-dir"], ws);
  const common = git(["rev-parse", "--git-common-dir"], ws);
  if (dir.status !== 0 || common.status !== 0) return `${ws} is not inside a git checkout`;
  if (real(path.resolve(ws, dir.stdout.trim())) !== real(path.resolve(ws, common.stdout.trim()))) {
    return `${ws} is a linked worktree; the lock is updated only in the primary checkout`;
  }
  return null;
}

const digest = (file) => {
  try { return createHash("sha256").update(readFileSync(file)).digest("hex"); } catch (error) { return error?.code === "ENOENT" ? "<missing>" : "<unreadable>"; }
};

function statusEntries(text) {
  const tokens = text.split("\0");
  const entries = [];
  for (let i = 0; i < tokens.length; i++) {
    const token = tokens[i];
    if (token.length < 4) continue;
    const entry = { key: token, paths: [token.slice(3)] };
    if (/[RC]/.test(token.slice(0, 2)) && tokens[i + 1]) { entry.paths.push(tokens[++i]); }
    entries.push(entry);
  }
  return entries;
}

function workspaceState(ws, top, git) {
  const tracked = git(["ls-files", "-z", "--", "."], ws);
  if (tracked.status !== 0) throw new CargoLockUpdateError(LOCK_UPDATE_CODES.CHECKOUT, `git ls-files failed under ${ws}`);
  const hashes = new Map();
  for (const rel of tracked.stdout.split("\0")) if (rel) hashes.set(rel, digest(path.join(ws, rel)));
  const status = git(["status", "--porcelain", "-z", "--untracked-files=all"], ws);
  if (status.status !== 0) throw new CargoLockUpdateError(LOCK_UPDATE_CODES.CHECKOUT, `git status failed under ${ws}`);
  return { top, hashes, entries: statusEntries(status.stdout) };
}

function outsideChanges(before, after, ws, lockPath) {
  const changed = new Set();
  for (const rel of new Set([...before.hashes.keys(), ...after.hashes.keys()])) {
    if (before.hashes.get(rel) !== after.hashes.get(rel)) changed.add(canonical(path.join(ws, rel)));
  }
  const beforeKeys = new Set(before.entries.map((entry) => entry.key));
  const afterKeys = new Set(after.entries.map((entry) => entry.key));
  for (const entry of [...before.entries, ...after.entries]) {
    if (beforeKeys.has(entry.key) !== afterKeys.has(entry.key)) for (const p of entry.paths) changed.add(canonical(path.resolve(before.top, p)));
  }
  changed.delete(canonical(lockPath));
  return [...changed].sort();
}

function restoreLock(lock, bytes) {
  if (bytes === null) rmSync(lock, { force: true });
  else writeFileSync(lock, bytes);
}

export function updateCargoLock({ manifest, pins, refreshWorkspace = false, cwd = process.cwd(), env = process.env, run = runCargoSync, git = gitRun, log = () => {} } = {}) {
  const refusal = snapshotRefusal(env);
  if (refusal) throw new CargoLockUpdateError(LOCK_UPDATE_CODES.SNAPSHOT, `refused: ${refusal}`);
  if (refreshWorkspace && pins?.length) throw new CargoLockUpdateError(LOCK_UPDATE_CODES.ARGS, "--refresh-workspace cannot be combined with --pin");
  const parsed = refreshWorkspace ? [] : parsePins(pins);
  if (typeof manifest !== "string" || !manifest) throw new CargoLockUpdateError(LOCK_UPDATE_CODES.ARGS, "--manifest <Cargo.toml> is required");
  const manifestPath = path.resolve(cwd, manifest);
  if (!existsSync(manifestPath) || !statSync(manifestPath).isFile()) throw new CargoLockUpdateError(LOCK_UPDATE_CODES.ARGS, `manifest not found: ${manifestPath}`);
  const ws = path.dirname(manifestPath);
  const lock = path.join(ws, "Cargo.lock");
  if (!existsSync(lock)) throw new CargoLockUpdateError(LOCK_UPDATE_CODES.NO_LOCK, `${lock} does not exist; an unlocked workspace has no lock to update`);
  const problem = primaryCheckoutProblem(ws, git);
  if (problem) throw new CargoLockUpdateError(LOCK_UPDATE_CODES.CHECKOUT, `refused: ${problem}`);
  const top = canonical(path.resolve(ws, git(["rev-parse", "--show-toplevel"], ws).stdout.trim()));
  // A member may have a stray lock next to its manifest. Cargo would update its
  // parent workspace instead, outside the lock we can verify and restore.
  if (refreshWorkspace) {
    const root = run(["locate-project", "--workspace", "--message-format", "plain", "--manifest-path", manifestPath], { cwd: ws, env, encoding: "utf8" });
    if (root?.status !== 0 || !root.stdout?.trim() || real(root.stdout.trim()) !== real(manifestPath)) {
      throw new CargoLockUpdateError(LOCK_UPDATE_CODES.CHECKOUT, `--refresh-workspace requires the Cargo workspace root manifest: ${root?.error?.message ?? root?.stderr?.trim() ?? manifestPath}`);
    }
  }
  const before = workspaceState(ws, top, git);
  const lockBytes = readFileSync(lock);
  try {
    const commands = refreshWorkspace
      ? [["update", "--workspace", "--manifest-path", manifestPath]]
      : parsed.map((pin) => cargoUpdateArgv({ manifest: manifestPath, ...pin }));
    for (const argv of commands) {
      log(`right-deps: cargo ${argv.join(" ")}  (${ws})`);
      const result = run(argv, { cwd: ws, env, stdio: "inherit" });
      if (result?.error) throw new CargoLockUpdateError(result.error.code ?? LOCK_UPDATE_CODES.FAILED, `cargo ${argv.join(" ")} could not run (${result.error.message})`);
      if (result?.status !== 0) throw new CargoLockUpdateError(LOCK_UPDATE_CODES.FAILED, `cargo ${argv.join(" ")} exited ${result?.status ?? "without status"}`);
      const outside = outsideChanges(before, workspaceState(ws, top, git), ws, lock);
      if (outside.length > 0) {
        throw new CargoLockUpdateError(LOCK_UPDATE_CODES.OUTSIDE_LOCK, `cargo update changed files other than ${lock}: ${outside.join(", ")}; the lock was restored (other files are left for review)`);
      }
    }
  } catch (error) {
    restoreLock(lock, lockBytes);
    throw error;
  }
  return { workspace: ws, lock, pins: parsed };
}

export function runCargoLockCommand(argv, { cwd = process.cwd(), env = process.env, run, git, log = (line) => console.log(line), fail = (line) => console.error(line) } = {}) {
  let manifest;
  let refreshWorkspace = false;
  const pins = [];
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--") continue;
    if (arg === "--help" || arg === "-h") { log(USAGE); return 0; }
    if (arg === "--refresh-workspace") {
      if (refreshWorkspace) { fail(USAGE); return 2; }
      refreshWorkspace = true;
      continue;
    }
    if (arg === "--manifest" || arg === "--pin") {
      const value = argv[i + 1];
      if (value === undefined || value.startsWith("--")) { fail(`right-deps: ${arg} needs a value\n${USAGE}`); return 2; }
      i++;
      if (arg === "--pin") pins.push(value);
      else if (manifest !== undefined) { fail(`right-deps: --manifest given twice\n${USAGE}`); return 2; }
      else manifest = value;
    } else {
      fail(`right-deps: unknown argument: ${arg}\n${USAGE}`);
      return 2;
    }
  }
  if (manifest === undefined || refreshWorkspace === (pins.length > 0)) { fail(USAGE); return 2; }
  try {
    const { lock, pins: applied } = updateCargoLock({ manifest, pins, refreshWorkspace, cwd, env, run, git, log });
    log(`right-deps: ${lock} updated (${refreshWorkspace ? "workspace" : applied.map((pin) => `${pin.crate} ${pin.version}`).join(", ")}); no other file changed`);
    return 0;
  } catch (error) {
    if (error instanceof CargoLockUpdateError) { fail(`right-deps: ${error.code}: ${error.message}`); return 1; }
    fail(`right-deps: ${error?.message ?? error}`);
    return 1;
  }
}
