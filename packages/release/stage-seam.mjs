import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { CARGO_REFUSAL_STATUS, appendLedger, readLedger, readLedgerDir, SCAN_TOKEN_ENV } from "./cargo-ledger.mjs";
import { SHIM_MAP_SCHEMA, directCargoShape, locateWorkspaceByWalk } from "./cargo-target-shim.mjs";
import { directCargoPath } from "./managed-cargo.mjs";
import { runSeamAdapterCall, runSeamCargoCall, runSeamCargoCallAsync, seamEnvPresent, settleSeamReceipt } from "./seam-broker.mjs";

export const CARRIED_CARGO_MAP_ENV = "RIGHTKIT_CARRIED_CARGO_MAP";
export const CARRIER_MISSING_CODE = "RK_CARGO_CARRIER_MISSING";
export const STAGE_REFUSAL_STATUS = CARGO_REFUSAL_STATUS;

const STAGE_REDIRECT = /^(--config|-Z|-C)(=|$)|^-[A-Za-z]*[CZ]/;
export function splitStageArgs(args) {
  const original = [...args];
  const words = [];
  let manifestPath = null;
  let atSeparator = false;
  for (let i = 0; i < original.length; i += 1) {
    const w = original[i];
    if (atSeparator) { words.push(w); continue; }
    if (w === "--") { atSeparator = true; words.push(w); continue; }
    if (w === "--manifest-path" || w.startsWith("--manifest-path=")) {
      const value = w === "--manifest-path" ? original[i + 1] : w.slice("--manifest-path=".length);
      if (w === "--manifest-path") i += 1;
      if (typeof value !== "string" || !value) return { refusal: { code: "RK_CARGO_BROKER_MANIFEST_PATH", message: "--manifest-path names no manifest" } };
      manifestPath = value;
      continue;
    }
    if (w === "--target-dir" || w.startsWith("--target-dir=")) return { refusal: { code: "RK_CARGO_REDIRECT", message: `\`cargo ${original.join(" ")}\` passes --target-dir; the broker pins a carried call's output directory` } };
    if (STAGE_REDIRECT.test(w)) return { refusal: { code: "RK_CARGO_REDIRECT", message: `\`cargo ${original.join(" ")}\` passes ${w}, which moves its working directory, configuration or output` } };
    words.push(w);
  }
  return { words, manifestPath };
}

export function carriedCargoMapOf(env = process.env) {
  const file = env?.[CARRIED_CARGO_MAP_ENV];
  if (typeof file !== "string" || !file) return null;
  try {
    const map = JSON.parse(fs.readFileSync(file, "utf8"));
    if (map?.schema !== SHIM_MAP_SCHEMA || map.mode !== "broker" || !map.broker || typeof map.ledgerDir !== "string" || !map.workspaces) throw new Error("not a broker-mode cargo target map");
    return { map };
  } catch (error) { return { error: `the carried cargo map ${file} cannot be read (${error.message})` }; }
}

function directCargoBin(env, platform = process.platform) {
  const pathKey = platform === "win32" ? (Object.keys(env).find((k) => k.toUpperCase() === "PATH") ?? "Path") : "PATH";
  const d = directCargoPath({ env: { ...env, PATH: env[pathKey] }, platform, gateWrappers: true });
  const names = platform === "win32" ? ["cargo.exe"] : ["cargo"];
  for (const dir of String(d.path ?? "").split(platform === "win32" ? ";" : ":").filter(Boolean)) for (const n of names) { const c = path.join(dir, n); if (fs.existsSync(c)) return c; }
  return null;
}

const refused = (code, message) => {
  const text = `rightkit-gate: ${code}: ${message}`;
  return { status: STAGE_REFUSAL_STATUS, signal: null, stdout: "", stderr: `${text}\n`, error: null, refusal: { code, message } };
};

export function runStageCargo(args, options = {}, { map, spawn = spawnSync, err = (m) => process.stderr.write(`${m}\n`) } = {}) {
  return stageCargo(args, options, { map, spawn, err }, runSeamCargoCall);
}

// The same call, but a seam call that captures its output does not block the gate while the broker runs it, so a stage can keep
// its next broker job queued (GC-A35). Refusals, direct reads and inherited output answer exactly as runStageCargo does.
export async function runStageCargoAsync(args, options = {}, { map, spawn = spawnSync, spawnAsync, err = (m) => process.stderr.write(`${m}\n`) } = {}) {
  const send = options.stdio === "inherit" || typeof spawnAsync !== "function" ? runSeamCargoCall : (words, callOptions) => runSeamCargoCallAsync(words, { ...callOptions, spawnAsync });
  return stageCargo(args, options, { map, spawn, err }, send);
}

function stageCargo(args, options, { map, spawn, err }, send) {
  const env = options.env ?? process.env;
  const cwd = path.resolve(options.cwd ?? process.cwd());
  const token = env[SCAN_TOKEN_ENV];
  let from = cwd;
  const original = [...args];
  const record = (entry) => appendLedger(map.ledgerDir, token, entry);
  const base = { id: `${process.pid}-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`, mode: "broker", cwd, argv: original };
  const refuse = (code, message) => {
    try { record({ ...base, status: "refused", code, message }); } catch {  }
    err(`rightkit-gate: ${code}: ${message}`);
    return refused(code, message);
  };
  const split = splitStageArgs(original);
  if (split.refusal) return refuse(split.refusal.code, split.refusal.message);
  const { words } = split;
  if (split.manifestPath !== null) from = path.dirname(path.resolve(cwd, split.manifestPath));
  let workspace;
  try {
    const manifest = locateWorkspaceByWalk(null, fs.realpathSync.native(from));
    workspace = fs.realpathSync.native(path.dirname(manifest));
  } catch (error) { return refuse("RK_CARGO_UNBOUND_WORKSPACE", `\`cargo ${words.join(" ")}\` from ${from}: its Cargo workspace cannot be resolved (${error.message}); a snapshot stage's Cargo calls run in the commit's workspaces`); }
  if (!Object.hasOwn(map.workspaces, workspace)) return refuse("RK_CARGO_UNBOUND_WORKSPACE", `\`cargo ${words.join(" ")}\` builds the Cargo workspace ${workspace}, which is not one this snapshot stage resolved (${Object.keys(map.workspaces).join(", ") || "none"})`);
  const capture = options.stdio === "inherit" ? "inherit" : "capture";
  const directShape = directCargoShape(words);
  if (directShape) {
    const realCargo = directCargoBin(env);
    if (!realCargo) return refuse("RK_CARGO_DIRECT_MISSING", `\`cargo ${words.join(" ")}\` compiles nothing and runs directly (GC-A11), but no cargo was found on the broker's toolchain or PATH`);
    let scratch;
    try { scratch = fs.mkdtempSync(path.join(os.tmpdir(), "rk-carried-read-")); }
    catch (error) { return refuse("RK_CARGO_DIRECT_SCRATCH", `cannot create a scratch target for \`cargo ${words.join(" ")}\` (${error.message})`); }
    const { CARGO_TARGET_DIR: _t, CARGO_BUILD_TARGET_DIR: _t2, ...rest } = env; void _t; void _t2;
    let r;
    try { r = spawn(realCargo, words, { cwd: from, env: { ...rest, CARGO: realCargo, CARGO_TARGET_DIR: scratch }, stdio: capture === "inherit" ? "inherit" : "pipe", encoding: "utf8", maxBuffer: options.maxBuffer ?? 1 << 28 }); }
    finally { try { fs.rmSync(scratch, { recursive: true, force: true }); } catch {  } }
    if (r.error) return refuse("RK_CARGO_DIRECT_FAILED", `${realCargo} did not start (${r.error.message})`);
    try { record({ ...base, status: "ran", direct: true, exit: r.status ?? null }); } catch {  }
    return { status: r.status ?? 1, signal: r.signal ?? null, stdout: r.stdout ?? "", stderr: r.stderr ?? "", error: null };
  }
  if (seamEnvPresent(env)) {
    try { record({ ...base, mode: "seam", workspace: map.workspaces[workspace], status: "pending", settled: false }); }
    catch (error) { return refuse("RK_CARGO_LEDGER", `the seam call cannot be filed for the parent before it is sent (${error.message}); nothing was submitted`); }
    const sent = send(words, { cwd: from, env, stdio: capture === "inherit" ? "inherit" : "pipe", client: map?.broker?.client ?? "rustright", spawnSync: spawn });
    const file = ({ result, ledger }) => {
      try { record({ ...base, mode: "seam", workspace: map.workspaces[workspace], ...ledger }); }
      catch (error) { return { ...result, status: result.status === 0 ? 1 : result.status, error: null, refusal: { code: "RK_CARGO_LEDGER", message: `the seam call's outcome could not be filed for the parent (${error.message})` } }; }
      if (result.refusal) err(`rightkit-gate: ${result.refusal.code}: ${result.refusal.message}`);
      return result;
    };
    return typeof sent?.then === "function" ? sent.then(file) : file(sent);
  }
  return refuse("RK_STAGE_NO_SEAM", `\`cargo ${words.join(" ")}\` compiles, and this stage child does not carry the seam variables; nothing was sent`);
}

export function runStageAdapter(adapter, args, options = {}, { map, spawn = spawnSync, err = (m) => process.stderr.write(`${m}\n`) } = {}) {
  const env = options.env ?? process.env;
  const cwd = path.resolve(options.cwd ?? process.cwd());
  const token = env[SCAN_TOKEN_ENV];
  if (seamEnvPresent(env)) {
    const snaps = adapterSnapshotWorkspaces(map.workspaces ?? {}, cwd);
    const row = { id: `${process.pid}-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`, mode: "seam", shim: "adapter", cwd, argv: args, adapter, workspaces: snaps.map((w) => map.workspaces[w]) };
    try { appendLedger(map.ledgerDir, token, { ...row, status: "pending", settled: false }); }
    catch (error) { const message = `the seam call cannot be filed for the parent before it is sent (${error.message}); nothing was submitted`; err(`rightkit-gate: RK_CARGO_LEDGER: ${message}`); return refused("RK_CARGO_LEDGER", message); }
    // The call returns once its process tree is gone; its receipt is read by id before anything reads this ledger (settlePendingSeam).
    const { result, ledger } = runSeamAdapterCall(adapter, args, { cwd, env, stdio: options.stdio === "inherit" ? "inherit" : "pipe", client: map?.broker?.client ?? "rustright", spawnSync: spawn, returnAtExit: true });
    try { appendLedger(map.ledgerDir, token, { ...row, ...ledger }); }
    catch (error) { return { ...result, status: result.status === 0 ? 1 : result.status, refusal: { code: "RK_CARGO_LEDGER", message: `the seam call's outcome could not be filed for the parent (${error.message})` } }; }
    return result;
  }
  const message = `the ${adapter} step does not carry the seam variables; nothing was sent`;
  err(`rightkit-gate: RK_STAGE_NO_SEAM: ${message}`);
  return refused("RK_STAGE_NO_SEAM", message);
}

export function installStageCarrier({ base, snapshotRoot, checkoutDirs, section, known = {}, realpath = (p) => fs.realpathSync.native(p), onDir = () => {} }) {
  const dir = fs.mkdtempSync(path.join(base, "rk-carrier-"));
  onDir(dir);
  try {
    const ledgerDir = path.join(dir, "ledger");
    fs.mkdirSync(ledgerDir, { recursive: true, mode: 0o700 });
    const workspaces = {};
    for (const [cargoDir, checkoutDir] of Object.entries(checkoutDirs)) workspaces[realpath(path.join(snapshotRoot, ...(cargoDir === "." ? [] : cargoDir.split("/"))))] = checkoutDir;
    const mapFile = path.join(dir, "cargo-target-map.json");
    fs.writeFileSync(mapFile, `${JSON.stringify({ schema: SHIM_MAP_SCHEMA, mode: "broker", identity: path.basename(dir), realCargo: null, shim: null, ledgerDir, workspaces, ...(Object.keys(known).length ? { knownOutputDirs: known } : {}), broker: { ...section, sentinel: path.join(dir, "unbound") } }, null, 2)}\n`, { mode: 0o644 });
    return { env: { [CARRIED_CARGO_MAP_ENV]: mapFile }, ledgerDir, dir, mode: "map", mapFile, shim: null, ...finish(ledgerDir, dir, workspaces) };
  } catch (error) { fs.rmSync(dir, { recursive: true, force: true }); throw error; }
}

const deepestRoot = (roots, file) => roots.filter((r) => file === r || file.startsWith(`${r}${path.sep}`)).sort((a, b) => b.length - a.length)[0] ?? null;

const deepestSnapshotRoot = (workspaces, file) => {
  let real = file;
  try { real = fs.realpathSync.native(file); } catch {  }
  return Object.keys(workspaces).filter((r) => real === r || real.startsWith(`${r}${path.sep}`)).sort((a, b) => b.length - a.length)[0] ?? null;
};

function adapterSnapshotWorkspaces(workspaces, cwd) {
  let real = cwd;
  try { real = fs.realpathSync.native(cwd); } catch {  }
  const under = Object.keys(workspaces).filter((r) => r === real || r.startsWith(`${real}${path.sep}`)).sort();
  if (under.length) return under;
  const inside = deepestSnapshotRoot(workspaces, cwd);
  return inside ? [inside] : [];
}

const outputsOf = (entry) => (typeof entry.outputDir === "string" ? [entry.outputDir] : []);
const callText = (e) => `${e.adapter ?? "cargo"} ${(e.argv ?? []).join(" ")}`.trim();

// Every call that returned at exit is followed to its receipt, by request id from the broker, and its row is settled: verified, or
// failed naming the job and the step that already ran on its output. Readers of the ledger call this first, so no stage passes, no
// output directory is handed on and no cache entry or seal is written while a receipt is still unread. A receipt the broker cannot
// produce leaves the row unsettled, which fails the stage.
export function settlePendingSeam(ledgerDir, { env = process.env, spawn = spawnSync, settle = settleSeamReceipt } = {}) {
  let names = [];
  try { names = fs.readdirSync(ledgerDir).filter((n) => n.endsWith(".jsonl")).sort(); } catch { return 0; }
  let settled = 0;
  for (const name of names) {
    const token = name.slice(0, -".jsonl".length);
    let entries;
    try { ({ entries } = readLedger(ledgerDir, token)); } catch { continue; }
    entries.forEach((e, i) => {
      if (e.status !== "pending-receipt" || typeof e.requestId !== "string") return;
      let fields;
      try { fields = settle(e, { env, spawnSync: spawn }); }
      catch (error) { fields = { status: "unsettled", settled: false, code: "RECEIPT_UNREAD", message: `the receipt of request ${e.requestId} cannot be read (${error.message})` }; }
      if (fields.status !== "verified") {
        const later = entries.slice(i + 1).find((x) => x.id !== e.id);
        fields = { ...fields, message: `request ${e.requestId} (${callText(e)}) returned at exit ${e.exit} and its receipt then failed: ${fields.message ?? fields.code}; ${later ? `the next step, ${callText(later)}, had already run on its output` : "no later step of this stage ran on its output"}` };
      }
      appendLedger(ledgerDir, token, { id: e.id, ...fields });
      settled += 1;
    });
  }
  return settled;
}

function finish(ledgerDir, dir, workspaces = {}) {
  const checkoutRoots = Object.values(workspaces);
  const read = () => { settlePendingSeam(ledgerDir); return readLedgerDir(ledgerDir); };
  return {
    async problems() {
      const { problems } = read();
      return [...problems];
    },
    seamUnsettled() { const { entries, malformed } = read(); return entries.filter((e) => e.mode === "seam" && e.settled !== true).length + malformed; },
    outputDirs() { return read().entries.filter((e) => e.status === "verified").flatMap(outputsOf); },
    outputsByWorkspace() {
      const out = new Map();
      for (const e of read().entries) {
        if (e.status !== "verified") continue;
        if (e.shim === "adapter" && e.mode === "seam") {
          for (const ws of Array.isArray(e.workspaces) ? e.workspaces : []) if (typeof e.outputDir === "string" && typeof ws === "string") out.set(ws, e.outputDir);
          continue;
        }
        if (typeof e.outputDir !== "string" || typeof e.workspace !== "string") continue;
        const root = deepestRoot(checkoutRoots, e.workspace);
        if (root) out.set(root, e.outputDir);
      }
      return [...out];
    },
    cleanup() { fs.rmSync(dir, { recursive: true, force: true }); },
  };
}

export function carriedLedgerIds(env = process.env) {
  const carried = carriedCargoMapOf(env);
  if (!carried?.map) return new Set();
  try { return new Set(readLedger(carried.map.ledgerDir, env[SCAN_TOKEN_ENV]).entries.map((e) => e.id)); } catch { return new Set(); }
}

export function carriedOutputDirsSince(env = process.env, before = new Set()) {
  const carried = carriedCargoMapOf(env);
  if (!carried?.map) return [];
  settlePendingSeam(carried.map.ledgerDir, { env });
  let entries = [];
  try { entries = readLedger(carried.map.ledgerDir, env[SCAN_TOKEN_ENV]).entries; } catch { return []; }
  return [...new Set(entries.filter((e) => e.status === "verified" && !before.has(e.id)).flatMap(outputsOf))];
}

export function carriedAdapterOutputDir(env, adapter, before = new Set()) {
  const carried = carriedCargoMapOf(env);
  if (!carried?.map) return null;
  settlePendingSeam(carried.map.ledgerDir, { env });
  let entries = [];
  try { entries = readLedger(carried.map.ledgerDir, env[SCAN_TOKEN_ENV]).entries; } catch { return null; }
  const mine = entries.filter((e) => e.status === "verified" && e.shim === "adapter" && e.adapter === adapter && !before.has(e.id) && typeof e.outputDir === "string");
  return mine.length ? mine.at(-1).outputDir : null;
}

export function carriedOutputDir(env, manifestPath, { preferNested = false } = {}) {
  const carried = carriedCargoMapOf(env);
  if (!carried?.map) return null;
  const { map } = carried;
  let root;
  try {
    const manifest = locateWorkspaceByWalk(null, fs.realpathSync.native(path.dirname(path.resolve(manifestPath))));
    root = map.workspaces[fs.realpathSync.native(path.dirname(manifest))];
  } catch { return null; }
  if (!root) return null;
  settlePendingSeam(map.ledgerDir, { env });
  let entries = [];
  try { entries = readLedger(map.ledgerDir, env[SCAN_TOKEN_ENV]).entries; } catch { entries = []; }
  const mine = []; const nested = [];
  for (const e of entries) {
    if (e.status !== "verified") continue;
    if (e.shim === "adapter" && e.mode === "seam") {
      if (typeof e.outputDir === "string" && Array.isArray(e.workspaces) && e.workspaces.includes(root)) { mine.push(e.outputDir); nested.push(e.outputDir); }
    } else if (typeof e.outputDir === "string" && typeof e.workspace === "string" && deepestRoot(Object.values(map.workspaces), e.workspace) === root) mine.push(e.outputDir);
  }
  if (preferNested && nested.length) return nested.at(-1);
  if (mine.length) return mine.at(-1);
  const known = map.knownOutputDirs?.[root];
  return typeof known === "string" && path.isAbsolute(known) ? known : null;
}
