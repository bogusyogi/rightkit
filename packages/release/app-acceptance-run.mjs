#!/usr/bin/env node
import { invokedDirectly } from "./invoked-directly.mjs";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { execFileSync, spawn } from "./background-process.mjs";
import { cacheStoreDir, descendantPidsFromEvents, exportWindowsProcesses, launch } from "./acceptance-launch.mjs";
import { factsOfRun, groupOf } from "./acceptance-cases.mjs";
import { programName, verifierArgv } from "./acceptance-lines.mjs";
import { judge, LINES } from "./app-acceptance-lines.mjs";
import { claimOf, sealedOfGatePath } from "./receipt-claim.mjs";
import { APP_ACCEPTANCE_VERDICT_SCHEMA, FULL_QUALIFICATION_TIER, HOST_PROMOTION_LINE_IDS, HOST_PROMOTION_TIER, appJudgeFileHashes } from "./app-acceptance-admission.mjs";
import { APP_CALLERS, judgeCallers, runGateFor } from "./acceptance-callers.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const ALL_PROBES = Object.freeze(["crossGate", "cacheTamper", "killRecover", "callers"]);
const plain = (p) => String(p ?? "").replace(/^\\\\\?\\/, "").replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
const git = (repo, args) => String(execFileSync("git", ["-C", repo, ...args], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], maxBuffer: 256 * 1024 * 1024 })).trim();
const json = (file) => { try { return JSON.parse(fs.readFileSync(file, "utf8").replace(/^\uFEFF/, "")); } catch { return null; } };
const cpuSamplesOf = (file) => { let text = ""; try { text = fs.readFileSync(file, "utf8"); } catch { text = ""; } return { samples: text.split(/\r?\n/).slice(1).map((l) => Number(/,"?(-?[\d.]+)"?\s*$/.exec(l)?.[1])).filter(Number.isFinite) }; };
// The gate ignores a sealed release already on disk for the commit it is run on when this is "1" in its environment (compile and package both run for real).
// The runner sets it for phase first only: repeat must find the work done, and next is a different commit.
export const IGNORE_SEALED_ENV = "RK_GATE_IGNORE_SEALED";
export function receiptsDirOf(managed, exists = fs.existsSync) {
  const current = path.join(managed, "build-control", "receipts");
  const legacy = path.join(managed, "rightkit-build-control", "receipts");
  return exists(current) ? current : exists(legacy) ? legacy : current;
}
// GC-A34 / AA06: a run whose Class B results were all served from the cache sent nothing to the broker. Its proof that the work went through this
// host's broker is the signed receipts of the jobs that produced the results it reused: each stored result names its receipt (snapshotEvidence), and
// a receipt counts only while its bytes still hash to what the result recorded. `decisionsDir` holds the gate's Class B decision records; only those
// written for `commit` during [fromMs, toMs] are read. Only a receipt the pinned broker runtime signed (`brokerDigest`) counts: one signed by an
// earlier broker is refused by both readers ("signed by another broker runtime"), so it is not listed.
export function reusedClaimsOf({ decisionsDir, storeDirs, commit, fromMs, toMs, brokerDigest, readFile = fs.readFileSync, list = fs.readdirSync, stat = fs.statSync }) {
  const claims = new Map();
  const hex64 = /^[0-9a-f]{64}$/;
  if (!hex64.test(String(brokerDigest ?? ""))) return [];
  let names = [];
  try { names = list(decisionsDir).filter((n) => n.endsWith(".json")); } catch { return []; }
  for (const name of names) {
    const file = path.join(decisionsDir, name);
    let st; try { st = stat(file); } catch { continue; }
    if (!(st.mtimeMs >= fromMs - 1000 && st.mtimeMs <= toMs + 5000)) continue;
    let doc; try { doc = JSON.parse(String(readFile(file))); } catch { continue; }
    if (!commit || doc?.commit !== commit) continue;
    for (const kept of Array.isArray(doc.retained) ? doc.retained : []) {
      if (kept?.status !== "pass") continue;
      for (const key of new Set([kept.key, kept.source?.key].filter((k) => hex64.test(String(k))))) {
        let row = null;
        for (const dir of storeDirs) { try { row = JSON.parse(String(readFile(path.join(dir, `${key}.json`)))).row ?? null; break; } catch { row = null; } }
        const ev = row?.snapshotEvidence;
        if (typeof ev?.receiptPath !== "string" || !hex64.test(String(ev.receiptSha256 ?? ""))) continue;
        let bytes; try { bytes = readFile(ev.receiptPath); } catch { continue; }
        if (crypto.createHash("sha256").update(bytes).digest("hex") !== ev.receiptSha256) continue;
        let receipt; try { receipt = JSON.parse(String(bytes)); } catch { continue; }
        if (receipt?.id !== ev.requestId || receipt?.publication?.payload?.broker?.brokerDigest !== brokerDigest) continue;
        const c = claimOf(receipt);
        if (c && !claims.has(c.id)) claims.set(c.id, { ...c, reused: true });
      }
    }
  }
  return [...claims.values()];
}
// A run on battery is suspended by Modern Standby (Windows) or sleep (macOS) mid-build: Tier 1 m1 on the Dell, 2 Dec 2026, froze in a
// signing step and its verdict was lost. The runner refuses to start a run unless the host draws mains power; unknown (a desktop with no
// battery, or a probe that fails) does not refuse.
export function powerSourceOf(platform, output) {
  const text = String(output ?? "");
  if (platform === "win32") { const line = text.trim().split(/\r?\n/).pop()?.trim(); return line === "Online" ? "ac" : line === "Offline" ? "battery" : "unknown"; }
  if (platform === "darwin") return /'AC Power'/.test(text) ? "ac" : /'Battery Power'/.test(text) ? "battery" : "unknown";
  return "unknown";
}

export function powerSourceNow(platform = process.platform, run = execFileSync) {
  try {
    if (platform === "win32") return powerSourceOf(platform, run("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", "Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.SystemInformation]::PowerStatus.PowerLineStatus"], { encoding: "utf8", windowsHide: true, timeout: 20000 }));
    if (platform === "darwin") return powerSourceOf(platform, run("pmset", ["-g", "batt"], { encoding: "utf8", timeout: 20000 }));
  } catch {  }
  return "unknown";
}

export function appDirOf(app) {
  const raw = app?.appDir;
  if (raw === undefined || raw === null) return null;
  const dir = String(raw).replace(/\\/g, "/").replace(/\/+$/, "");
  if (!dir || path.posix.isAbsolute(dir) || /^[a-z]:/i.test(dir) || dir.split("/").some((part) => part === ".." || part === "")) throw new Error(`${app?.name ?? "an app"}: appDir ${JSON.stringify(raw)} must be a relative path inside the repository`);
  return dir === "." ? null : dir.replace(/^(\.\/)+/, "");
}
const moveAside = (from, to) => { if (!fs.existsSync(from)) return false; fs.mkdirSync(path.dirname(to), { recursive: true }); fs.renameSync(from, to); return true; };

export function defaultClient(managed, platform = process.platform, exists = fs.existsSync) {
  const installed = path.join(managed, "runtime-current", platform === "win32" ? "rustright.exe" : "rustright");
  return exists(installed) ? installed : "rustright";
}
export function lockHeldMsOf(log) {
  const at = /^(\S+Z)\s+(?:rightkit-gate: )?snapshot lock held\b/m.exec(String(log ?? ""))?.[1];
  return at ? Date.parse(at) : NaN;
}

export function workspacesAt(repo, commit, run = git) {
  return run(repo, ["ls-tree", "-r", "--name-only", commit]).split("\n").filter((p) => /(^|\/)Cargo\.lock$/.test(p)).map((p) => (p.includes("/") ? p.slice(0, p.lastIndexOf("/")) : ".")).sort();
}
const TAURI_CONF_NAMES = Object.freeze(["tauri.conf.json", "tauri.conf.json5", "Tauri.toml"]);
// Mirrors sidecarBoundCrate in deterministic-scans.mjs (the gate's own test): a Tauri config binds its crate when it lists an externalBin or names a frontendDist.
export function tauriConfigBinds(body) {
  try {
    const conf = JSON.parse(body);
    const list = conf?.bundle?.externalBin ?? conf?.tauri?.bundle?.externalBin;
    if (Array.isArray(list) && list.length) return true;
    const dist = conf?.bundle?.frontendDist ?? conf?.frontendDist ?? conf?.tauri?.bundle?.frontendDist ?? conf?.build?.frontendDist;
    return (typeof dist === "string" && dist.length > 0) || (Array.isArray(dist) && dist.length > 0);
  } catch {  }
  return /(^|[\s{,"'])externalBin["']?\s*[:=]\s*\[\s*["']/.test(body) || /(^|[\s{,"'])frontendDist["']?\s*[:=]\s*(\[\s*)?["']/.test(body);
}
export function sidecarBoundCratesAt(repo, commit, run = git) {
  const files = run(repo, ["ls-tree", "-r", "--name-only", commit]).split("\n").filter(Boolean);
  const present = new Set(files);
  const bound = new Set();
  for (const manifest of files.filter((p) => /(^|\/)Cargo\.toml$/.test(p))) {
    const dir = manifest.includes("/") ? manifest.slice(0, manifest.lastIndexOf("/")) : ".";
    const at = (base, name) => (base === "." ? name : `${base}/${name}`);
    const binds = [dir, at(dir, "src-tauri")].some((base) => TAURI_CONF_NAMES.some((name) => {
      const file = at(base, name);
      if (!present.has(file)) return false;
      let body = ""; try { body = run(repo, ["show", `${commit}:${file}`]); } catch { return false; }
      return tauriConfigBinds(body);
    }));
    if (!binds) continue;
    let text = ""; try { text = run(repo, ["show", `${commit}:${manifest}`]); } catch { continue; }
    const name = /\[package\][^[]*?^name\s*=\s*"([^"]+)"/m.exec(text)?.[1];
    if (name) bound.add(name);
  }
  return bound;
}
export function workspaceSources(repo, commit, ws, run = git) {
  const files = run(repo, ["ls-tree", "-r", "--name-only", commit]).split("\n");
  const manifests = new Set(files.filter((p) => /(^|\/)Cargo\.toml$/.test(p)));
  const norm = (p) => { const out = []; for (const part of p.split("/")) { if (part === "" || part === ".") continue; if (part === "..") out.pop(); else out.push(part); } return out.join("/") || "."; };
  const seen = new Set([ws]); const todo = [ws];
  while (todo.length) {
    const dir = todo.pop(); const under = dir === "." ? [...manifests] : [...manifests].filter((m) => m === `${dir}/Cargo.toml` || m.startsWith(`${dir}/`));
    for (const manifest of under) {
      let text = ""; try { text = run(repo, ["show", `${commit}:${manifest}`]); } catch { continue; }
      const base = manifest.includes("/") ? manifest.slice(0, manifest.lastIndexOf("/")) : ".";
      for (const m of text.matchAll(/\bpath\s*=\s*"([^"]+)"/g)) { const target = norm(`${base}/${m[1]}`); if (!seen.has(target) && (manifests.has(target === "." ? "Cargo.toml" : `${target}/Cargo.toml`))) { seen.add(target); todo.push(target); } }
    }
  }
  return seen;
}
const SHARED = /(^|\/)(rust-toolchain(\.toml)?|\.cargo\/[^/]+)$/;
export function touchedWorkspaces(repo, base, next, run = git) {
  const changed = run(repo, ["diff", "--name-only", base, next]).split("\n").filter(Boolean);
  const touched = new Set();
  for (const ws of workspacesAt(repo, next, run)) {
    const dirs = workspaceSources(repo, next, ws, run);
    const under = (file, dir) => dir === "." || file === dir || file.startsWith(`${dir}/`);
    const shared = changed.some((f) => SHARED.test(f) && under(ws === "." ? f : `${ws}/x`, f.replace(SHARED, "").replace(/\/$/, "") || "."));
    if (shared || changed.some((f) => [...dirs].some((d) => under(f, d)))) touched.add(ws);
  }
  return touched;
}

const windowsProcesses = () => {
  try {
    const text = execFileSync("powershell", ["-NoProfile", "-NonInteractive", "-Command", "Get-CimInstance Win32_Process | ForEach-Object { '{0} {1} {2}' -f $_.ProcessId, $_.ParentProcessId, $_.CreationDate.ToUniversalTime().ToString('o') }"], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] });
    return text.split(/\r?\n/).filter(Boolean).map((l) => { const [pid, ppid, t] = l.trim().split(" "); return { pid: Number(pid), ppid: Number(ppid), startMs: Date.parse(t) }; }).filter((p) => Number.isInteger(p.pid) && Number.isInteger(p.ppid) && Number.isFinite(p.startMs));
  } catch { return null; }
};

export const killTree = (pid, { historicalEvents = [] } = {}) => {
  if (process.platform !== "win32") { try { process.kill(pid, "SIGKILL"); } catch {  } return; }
  const before = windowsProcesses();
  const root = before?.find((p) => p.pid === pid) ?? null;
  const since = root ? root.startMs - 1000 : Date.now() - 24 * 3600 * 1000;
  const tree = descendantPidsFromEvents(pid, historicalEvents);
  const grow = (list) => { let grew = true; while (grew) { grew = false; for (const p of list) if (!tree.has(p.pid) && tree.has(p.ppid) && p.startMs >= since) { tree.add(p.pid); grew = true; } } };
  grow(before ?? []);
  try { execFileSync("taskkill", ["/PID", String(pid), "/T", "/F"], { stdio: "ignore" }); } catch {  }
  const deadline = Date.now() + 20_000;
  while (Date.now() < deadline) {
    const live = windowsProcesses();
    if (!live) return;
    grow(live);
    const left = live.filter((p) => tree.has(p.pid) && p.startMs >= since);
    if (!left.length) return;
    for (const p of left) { try { execFileSync("taskkill", ["/PID", String(p.pid), "/T", "/F"], { stdio: "ignore" }); } catch {  } }
  }
};

export function startCpuSampler(file) {
  if (process.platform !== "win32") return { stop: () => ({ samples: [] }) };
  let child = null;
  try { fs.rmSync(file, { force: true }); child = spawn("typeperf", ["\\Processor(_Total)\\% Processor Time", "-si", "1", "-f", "CSV", "-o", file, "-y"], { stdio: "ignore" }); } catch { child = null; }
  return { stop: () => { try { child?.kill(); } catch {  } return cpuSamplesOf(file); } };
}
const WINDOW_WATCH = String.raw`
param([string]$Out,[string]$Stop)
Add-Type -TypeDefinition @"
using System; using System.Text; using System.Runtime.InteropServices; using System.Collections.Generic;
public static class RkWin {
  delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr l);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
  [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
  public static List<string> List() {
    var o = new List<string>();
    EnumWindows((h, l) => { if (!IsWindowVisible(h)) return true; RECT r; GetWindowRect(h, out r); if (r.R - r.L <= 0 || r.B - r.T <= 0) return true;
      uint pid; GetWindowThreadProcessId(h, out pid); var c = new StringBuilder(256); GetClassName(h, c, 256); var t = new StringBuilder(256); GetWindowText(h, t, 256);
      o.Add(h.ToInt64() + "\t" + pid + "\t" + c + "\t" + t); return true; }, IntPtr.Zero);
    return o;
  }
}
"@
$base = @{}; foreach ($l in [RkWin]::List()) { $base[$l.Split([char]9)[0]] = 1 }
# Every process alive now, with its parent and start time: a window opened later by one of these is traced through this table, not guessed.
$table = @(); try { $table = @(Get-CimInstance Win32_Process -ErrorAction Stop | ForEach-Object { @{ pid = [int]$_.ProcessId; ppid = [int]$_.ParentProcessId; started = $(if ($_.CreationDate) { $_.CreationDate.ToUniversalTime().ToString("o") } else { $null }) } }) } catch { }
$seen = @{}; $n = 0
while (-not (Test-Path -LiteralPath $Stop)) {
  foreach ($l in [RkWin]::List()) {
    $p = $l.Split([char]9)
    if (-not $base.ContainsKey($p[0]) -and -not $seen.ContainsKey($p[0])) {
      $exe = $null; try { $exe = (Get-Process -Id ([int]$p[1]) -ErrorAction Stop).ProcessName } catch { }
      $seen[$p[0]] = @{ pid = [int]$p[1]; exe = $exe; class = $p[2]; title = $p[3]; firstSeenAt = (Get-Date).ToUniversalTime().ToString("o") }
    }
  }
  $n++; Start-Sleep -Milliseconds 100
}
@{ ok = $true; samples = $n; seen = @($seen.Values); baseline = $table } | ConvertTo-Json -Depth 4 -Compress | Set-Content -LiteralPath $Out -Encoding UTF8
`;
export function ownerTracer({ events = [], baseline = null, roots, continuous = false }) {
  const byPid = new Map(); const add = (pid, ppid, at) => { if (!Number.isInteger(pid)) return; if (!byPid.has(pid)) byPid.set(pid, []); byPid.get(pid).push({ ppid, at }); };
  for (const b of baseline ?? []) add(b.pid, b.ppid, Date.parse(b.started));
  for (const e of events) if (e.id === 4688) add(e.pid, e.ppid, Date.parse(e.time));
  for (const list of byPid.values()) list.sort((a, b) => (Number.isFinite(a.at) ? a.at : -Infinity) - (Number.isFinite(b.at) ? b.at : -Infinity));
  const entry = (pid, at) => { const list = byPid.get(pid); if (!list) return null; if (!Number.isFinite(at)) return list[list.length - 1]; let hit = null; for (const n of list) if (!Number.isFinite(n.at) || n.at <= at) hit = n; return hit; };
  const isRoot = (pid, at) => { const life = roots.get(pid); return Boolean(life) && (!Number.isFinite(at) || (at >= life.from - 5000 && at <= life.to + 5000)); };
  return (pid, at = NaN) => {
    if (isRoot(pid, at)) return true;
    let node = entry(pid, at);
    if (!node) return byPid.has(pid) ? false : Array.isArray(baseline) ? null : continuous ? false : null;
    for (let i = 0; i < 64; i++) {
      if (isRoot(node.ppid, node.at)) return true;
      const parent = entry(node.ppid, node.at); if (!parent) return false;
      node = parent;
    }
    return false;
  };
}
export function hashTestPrograms(jobs) {
  const out = {};
  for (const j of jobs) for (const exe of Array.isArray(j.testExecutables) ? j.testExecutables : []) {
    const f = typeof exe === "string" ? exe : exe?.path; if (typeof f !== "string") continue;
    try { out[plain(f)] = crypto.createHash("sha256").update(fs.readFileSync(f.replace(/^\\\\\?\\/, ""))).digest("hex"); } catch {  }
  }
  return out;
}
export function startWindowWatch(dir) {
  if (process.platform !== "win32") return { stop: async () => ({ ok: false, problem: "no window watcher on this platform" }) };
  const out = path.join(dir, "windows.json"); const stopFile = path.join(dir, "windows.stop"); const script = path.join(dir, "window-watch.ps1");
  fs.rmSync(out, { force: true }); fs.rmSync(stopFile, { force: true }); fs.writeFileSync(script, WINDOW_WATCH);
  let child = null; let problem = null;
  try { child = spawn("powershell.exe", ["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", `& ([scriptblock]::Create((Get-Content -Raw -LiteralPath '${script.replace(/'/g, "''")}'))) -Out '${out.replace(/'/g, "''")}' -Stop '${stopFile.replace(/'/g, "''")}'`], { stdio: "ignore" }); child.on("error", (e) => { problem = e.message; }); }
  catch (e) { problem = e.message; }
  return {
    stop: async () => {
      try { fs.writeFileSync(stopFile, "stop"); } catch {  }
      for (let i = 0; i < 100 && !fs.existsSync(out); i++) await new Promise((r) => setTimeout(r, 100));
      try { child?.kill(); } catch {  }
      return json(out) ?? { ok: false, problem: problem ?? "the watcher wrote no record" };
    },
  };
}

export function receiptExtras(file) {
  const doc = json(file); if (!doc) return {};
  const d = doc.provenance?.payload && typeof doc.provenance.payload === "object" ? { ...doc, ...doc.provenance.payload } : doc;
  const time = (v) => { const t = Date.parse(v); return Number.isFinite(t) ? t : NaN; };
  const blockers = (d.scheduler?.blockers ?? []).map((b) => (typeof b === "string" ? b : b?.reason ?? b?.kind ?? JSON.stringify(b)));
  const cancellation = d.cancellation ?? d.result?.cancellation ?? null;
  const rebuiltList = d.attribution?.rebuilt;
  const rebuiltPackages = Array.isArray(rebuiltList?.packages) ? rebuiltList.packages.map((p) => (typeof p === "string" ? p : p?.package ? (p.version ? `${p.package}@${p.version}` : String(p.package)) : "")).filter(Boolean) : null;
  return {
    spawned: time(d.scheduler?.spawnedAt),
    // The process's exit (start plus its run), which the broker's finish (snapshot check, receipt, persist) follows: the gate's next
    // step may start from here (GC-A33), so AA04 and AA05 measure from it, not from the terminal state.
    exited: Number.isFinite(time(d.scheduler?.spawnedAt)) && Number.isFinite(Number(d.timingsMs?.cargo)) && d.timingsMs?.cargo !== null ? time(d.scheduler.spawnedAt) + Number(d.timingsMs.cargo) : NaN,
    blockers, rebuilt: Number.isFinite(Number(d.attribution?.rebuilt?.count)) && d.attribution?.rebuilt ? Number(d.attribution.rebuilt.count) : null,
    rebuiltPackages, rebuiltTruncated: rebuiltPackages ? rebuiltList.truncated !== false : null,
    cancelReason: d.cancelReason ?? cancellation?.cancelReason ?? null, cancelRequester: cancellation?.requester ?? null,
    adapter: d.stage?.source === "adapter" ? d.stage.name : d.request?.kind === "adapter" ? d.request.adapter ?? "adapter" : null, lane: d.lane ?? null,
    brokerPid: d.broker?.pid ?? null, jobPid: d.processOwnership?.pid ?? null,
  };
}
export function runRecordOf(recordsDir, pid) {
  let names = []; try { names = fs.readdirSync(recordsDir).filter((n) => n.endsWith(`-${pid}.json`)).sort(); } catch { return null; }
  return names.length ? json(path.join(recordsDir, names[names.length - 1])) : null;
}

function prepareSecondGate(resolvedGate, out, explicitSecond) {
  if (explicitSecond) return path.resolve(explicitSecond);
  const pkgRoot = path.dirname(path.dirname(resolvedGate));
  const destRoot = path.join(out, "gate-second-copy");
  fs.rmSync(destRoot, { recursive: true, force: true });
  const isNodeModulesLayout = path.basename(pkgRoot) === "release"
    && path.basename(path.dirname(pkgRoot)) === "@rightkit"
    && path.basename(path.dirname(path.dirname(pkgRoot))) === "node_modules";
  if (isNodeModulesLayout) {
    const nm = path.dirname(path.dirname(pkgRoot));
    const destNm = path.join(destRoot, "node_modules");
    fs.cpSync(nm, destNm, { recursive: true, dereference: true });
    const pkgJson = JSON.parse(fs.readFileSync(path.join(pkgRoot, "package.json"), "utf8"));
    for (const dep of Object.keys(pkgJson.dependencies ?? {})) {
      const destDep = path.join(destNm, ...dep.split("/"));
      if (fs.existsSync(destDep)) continue;
      const pnpmDir = path.join(nm, ".pnpm");
      const hit = fs.existsSync(pnpmDir) ? fs.readdirSync(pnpmDir).find((d) => d.startsWith(`${dep.replace("/", "+")}@`)) : null;
      const src = hit ? path.join(pnpmDir, hit, "node_modules", ...dep.split("/")) : path.join(nm, ...dep.split("/"));
      if (fs.existsSync(src)) fs.cpSync(src, destDep, { recursive: true, dereference: true });
    }
    return path.join(destRoot, "node_modules", "@rightkit", "release", "bin", "rightkit-gate.mjs");
  }
  fs.cpSync(pkgRoot, destRoot, { recursive: true, dereference: true });
  return path.join(destRoot, "bin", "rightkit-gate.mjs");
}

async function setAsideStageReceipts(repo, commit, asideDir) {
  const { gateStateDir } = await import("./gate-stages.mjs");
  const common = path.resolve(repo, git(repo, ["rev-parse", "--git-common-dir"]));
  const receipts = path.join(gateStateDir(common), "receipts");
  const moved = [];
  for (const f of fs.existsSync(receipts) ? fs.readdirSync(receipts) : []) {
    if (f === `${commit}.json` || f.startsWith(`${commit}--`)) {
      if (moveAside(path.join(receipts, f), path.join(asideDir, f))) moved.push(f);
    }
  }
  return () => {
    for (const f of moved) if (!fs.existsSync(path.join(receipts, f))) moveAside(path.join(asideDir, f), path.join(receipts, f));
  };
}

function tamperClassACacheEntry(storeDir, heldDir) {
  if (!storeDir || !fs.existsSync(storeDir)) return { row: null, restore: () => {} };
  const entries = [];
  for (const n of fs.readdirSync(storeDir).filter((x) => x.endsWith(".json"))) {
    const d = json(path.join(storeDir, n));
    const id = d?.row?.id;
    if (typeof id === "string" && d?.row?.status === "pass" && !/^(clippy|doc|test|build|check):/.test(id)) entries.push({ name: n, id });
  }
  const preferred = ["license", "secret-scan", "json-parse", "toml-parse", "yaml-parse"];
  const picked = preferred.find((id) => entries.some((e) => e.id === id)) ?? entries[0]?.id ?? null;
  if (!picked) return { row: null, restore: () => {} };
  fs.mkdirSync(heldDir, { recursive: true });
  const moved = entries.filter((e) => e.id === picked).map((e) => e.name);
  for (const n of moved) moveAside(path.join(storeDir, n), path.join(heldDir, n));
  return {
    row: picked,
    restore: () => { for (const n of moved) if (!fs.existsSync(path.join(storeDir, n))) moveAside(path.join(heldDir, n), path.join(storeDir, n)); },
  };
}

async function main() {
  const argv = process.argv.slice(2);
  const opt = (n) => { const i = argv.indexOf(n); return i < 0 ? null : argv[i + 1]; };
  const all = (n) => argv.flatMap((a, i) => (a === n ? [argv[i + 1]] : []));
  const out = opt("--out"); const gate = opt("--gate"); const managed = opt("--managed");
  if (!out || !gate || !managed) {
    console.error("usage: app-acceptance-run.mjs --out <dir> --gate <rightkit-gate.mjs> --managed <data root> [--repo-root <RightKit checkout>] [--commit <sha>] [--tree <sha>] [--config <file>] [--tier 1|2] [--apps a,b] [--phases first,repeat,next] [--no-twice] [--gate-second <path>] [--no-probes] [--probes list] [--rustright <client>] [--env NAME=VALUE] [--path-first <dir>] [--broker-pid <pid>] [--plan]");
    process.exit(2);
  }
  if (!argv.includes("--judge-only") && powerSourceNow() === "battery") {
    console.error("app-acceptance-run: this host is on battery. Plug it in: a run on battery is suspended by the OS mid-build and its verdict is lost (Tier 1 m1, 2 Dec 2026)");
    process.exit(2);
  }
  const cfgFile = opt("--config") ?? path.join(here, "app-acceptance.json");
  const cfg = JSON.parse(fs.readFileSync(cfgFile, "utf8"));
  // GC-A34 Two-Tier Promotion. --tier 1 is the host promotion run: hostPromotion.app alone, launched twice at once in phase first, then repeated; no next
  // commit and no probes. Its app, phases and probes are fixed, so nothing may narrow or widen them. Without --tier the run is Tier 2, the full qualification.
  const tierOpt = opt("--tier");
  if (tierOpt !== null && tierOpt !== "1" && tierOpt !== "2") { console.error(`app-acceptance-run: --tier is 1 (host promotion) or 2 (full qualification), not ${JSON.stringify(tierOpt)}`); process.exit(2); }
  const tier = tierOpt === "1" ? HOST_PROMOTION_TIER : FULL_QUALIFICATION_TIER;
  const hostApp = cfg.hostPromotion?.app ?? null;
  if (tier === HOST_PROMOTION_TIER) {
    const fixed = ["--apps", "--phases", "--no-twice", "--probes", "--no-probes"].filter((n) => argv.includes(n));
    if (fixed.length) { console.error(`app-acceptance-run: --tier 1 fixes the app, the phases, the twice launch and the probes (GC-A34); ${fixed.join(", ")} cannot be passed with it`); process.exit(2); }
    if (typeof hostApp !== "string" || !cfg.apps.some((a) => a.name === hostApp)) { console.error(`app-acceptance-run: ${cfgFile} names no hostPromotion.app among its apps, so there is no Tier 1 app`); process.exit(2); }
  }
  const wantApps = tier === HOST_PROMOTION_TIER ? [hostApp] : (opt("--apps")?.split(",") ?? null);
  const phasesWanted = tier === HOST_PROMOTION_TIER ? ["first", "repeat"] : (opt("--phases")?.split(",") ?? ["first", "repeat", "next"]);
  const twiceWanted = !argv.includes("--no-twice") && phasesWanted.includes("first");
  const twiceAppName = tier === HOST_PROMOTION_TIER ? hostApp : cfg.twiceApp;
  const noProbes = argv.includes("--no-probes");
  const probesWanted = tier === HOST_PROMOTION_TIER || noProbes ? [] : (opt("--probes")?.split(",").filter(Boolean) ?? (phasesWanted.includes("first") ? [...ALL_PROBES] : []));
  const explicitGateSecond = opt("--gate-second");
  const client = opt("--rustright") ?? defaultClient(managed);
  const judgeOnly = argv.includes("--judge-only");
  const env = { ...process.env };
  const envSet = {};
  for (const pair of all("--env")) { const i = String(pair).indexOf("="); if (i > 0) { env[pair.slice(0, i)] = pair.slice(i + 1); envSet[pair.slice(0, i)] = pair.slice(i + 1); } }
  if (IGNORE_SEALED_ENV in envSet) { console.error(`app-acceptance-run: ${IGNORE_SEALED_ENV} is set by the runner for phase first only; it cannot be passed with --env`); process.exit(2); }
  delete env[IGNORE_SEALED_ENV];
  const firstEnv = { ...env, [IGNORE_SEALED_ENV]: "1" };
  const pathFirst = opt("--path-first");
  if (pathFirst) { const key = Object.keys(env).find((k) => k.toLowerCase() === "path") ?? "PATH"; env[key] = `${pathFirst}${path.delimiter}${env[key] ?? ""}`; firstEnv[key] = env[key]; }
  const receiptsDir = receiptsDirOf(managed);
  const snapshotsRoot = path.join(managed, "snapshots");
  const recordsDir = path.join(managed, "runs", "records");
  const apps = cfg.apps.filter((a) => !wantApps || wantApps.includes(a.name)).map((a) => {
    const repo = a.repo[process.platform]; if (!repo) throw new Error(`${a.name} has no checkout for ${process.platform}`);
    const base = git(repo, ["rev-parse", `${a.base}^{commit}`]);
    const next = git(repo, ["rev-parse", `${a.next}^{commit}`]);
    return { name: a.name, repo, appDir: appDirOf(a), base, baseTree: git(repo, ["rev-parse", `${base}^{tree}`]), next, nextTree: git(repo, ["rev-parse", `${next}^{tree}`]) };
  });
  // The RightKit checkout the verdict is for. The gate under test is usually a sealed candidate outside any checkout, so its own location says nothing about the release commit.
  const repoRootOpt = opt("--repo-root");
  const repoRoot = repoRootOpt ? path.resolve(repoRootOpt) : path.resolve(here, "../..");
  let commit = opt("--commit"); let tree = opt("--tree");
  if (!commit) { try { commit = git(repoRoot, ["rev-parse", "HEAD^{commit}"]); } catch { commit = null; } }
  if (commit && !tree) { try { tree = git(repoRoot, ["rev-parse", `${commit}^{tree}`]); } catch { tree = null; } }
  if (repoRootOpt && (!commit || !tree)) throw new Error(`--repo-root ${repoRoot} does not give a commit and tree${opt("--commit") ? ` for ${opt("--commit")}` : ""}: the verdict would name no release commit`);
  // The judge's files are the candidate gate's own copies (what the trusted-gate promotion hashes), not the copies beside this runner.
  const judgeDir = path.dirname(path.dirname(path.resolve(gate)));
  const runId = crypto.randomBytes(32).toString("hex");
  const host = process.platform === "win32" ? "dell" : process.platform === "darwin" ? "mac" : "linux";
  const hostTarget = process.platform === "win32" ? "x86_64-pc-windows-msvc" : process.platform === "darwin" ? (process.arch === "arm64" ? "aarch64-apple-darwin" : "x86_64-apple-darwin") : "x86_64-unknown-linux-gnu";
  console.log(`app acceptance (tier ${tier}, ${tier === HOST_PROMOTION_TIER ? "host promotion" : "full qualification"}): gate ${gate}\n  managed ${managed}\n  stage ${cfg.stage}; phases ${phasesWanted.join(", ")}${twiceWanted ? `; ${twiceAppName} launched twice in the first phase` : ""}; probes ${probesWanted.length ? probesWanted.join(", ") : "none"}${explicitGateSecond ? `; second gate ${explicitGateSecond}` : ""}`);
  for (const a of apps) console.log(`  ${a.name}: ${a.repo} base ${a.base.slice(0, 12)} next ${a.next.slice(0, 12)}`);
  if (argv.includes("--plan")) { console.log("plan only; nothing launched"); return; }
  fs.mkdirSync(out, { recursive: true });
  if (judgeOnly) {
    // --judge-only re-reads a finished run; it must be the run of this same --gate. The cross-gate probe legitimately launched a second gate, so its directory is exempt.
    const norm = (p) => { const r = path.resolve(String(p)); return process.platform === "win32" ? r.toLowerCase() : r; };
    const requestedGate = norm(gate);
    for (const entry of fs.readdirSync(out, { withFileTypes: true })) {
      if (!entry.isDirectory() || entry.name.endsWith("-cross-gate")) continue;
      const launchFile = path.join(out, entry.name, "launch.json");
      if (!fs.existsSync(launchFile)) continue;
      const recorded = json(launchFile)?.gate?.path;
      if (typeof recorded !== "string" || !recorded || norm(recorded) !== requestedGate) {
        console.error(`app-acceptance-run: --judge-only refuses ${path.join(out, entry.name)}: it was run with gate ${typeof recorded === "string" && recorded ? recorded : "(none recorded in launch.json)"}, but --gate is ${path.resolve(gate)}`);
        process.exit(2);
      }
    }
  }
  const pin = json(path.join(managed, "pins", `broker-${process.platform}.json`));
  const verify = (body) => {
    if (!pin) return { ok: false, problems: [`no broker pin at ${path.join(managed, "pins")}`] };
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-verify-")); const file = path.join(dir, "receipt.json"); fs.writeFileSync(file, body);
    const a = verifierArgv({ file, body, key: pin.publicKey, keyId: pin.keyId, host: pin.host, brokerDigest: pin.brokerDigest });
    try { if (!a) return { ok: false, problems: ["the receipt names no job id, nonce or request digest"] }; execFileSync(client, a, { stdio: ["ignore", "pipe", "pipe"], env }); return { ok: true, problems: [] }; }
    catch (e) { return { ok: false, problems: [String(e.stderr ?? e.message).trim().split(/\r?\n/).pop()] }; }
    finally { fs.rmSync(dir, { recursive: true, force: true }); }
  };
  const cpu = judgeOnly ? { stop: () => cpuSamplesOf(path.join(out, "cpu.csv")) } : startCpuSampler(path.join(out, "cpu.csv"));
  const windows = judgeOnly ? { stop: async () => json(path.join(out, "windows.json")) ?? { ok: false, problem: "this folder holds no window record" } } : startWindowWatch(out);
  const roots = new Map(); const events = []; let continuous = true;
  const nestedAppDirOf = (app, commit) => {
    try {
      const listed = git(app.repo, ["ls-tree", "-r", "--name-only", "-z", commit]);
      const dirs = [...new Set(listed.split("\0").filter((f) => /(^|\/)right-release\.config\.(json|mjs)$/.test(f)).map((f) => path.posix.dirname(f)))];
      return dirs.length === 1 && dirs[0] !== "." ? dirs[0] : null;
    } catch { return null; }
  };
  const one = async (app, phase, runCommit, { gatePath = gate, runEnv = env, lockName = `${app.name}-${phase}.launch.lock`, onStart = null, killedFlag = () => false } = {}) => {
    const dir = path.join(out, `${app.name}-${phase}`);
    const nestedDir = app.appDir ?? nestedAppDirOf(app, runCommit);
    const code = judgeOnly ? (json(path.join(dir, "launch.json"))?.exit ?? null)
      : await launch({ out: dir, commit: runCommit, kind: cfg.stage, receiptsDir, repo: app.repo, gate: gatePath, lock: path.join(out, lockName), gateArgs: ["--to", cfg.stage, ...(nestedDir ? ["--app-dir", nestedDir] : []), ...(cfg.stage === "package" ? ["--platform", process.platform === "win32" ? "win" : "mac"] : [])], env: runEnv, snapshotsRoot, managedRoot: managed, onStart });
    const l = json(path.join(dir, "launch.json")) ?? {};
    if (Number.isInteger(l.gatePid)) roots.set(l.gatePid, { from: Date.parse(l.startedAt), to: Date.parse(l.endedAt) });
    const processes = json(path.join(dir, "processes.json")); if (processes?.continuous !== true) continuous = false;
    for (const e of processes?.events ?? []) events.push(e);
    let f = factsOfRun(dir, { repo: app.repo, receiptsDir, verify, killed: killedFlag() || !!l.signal });
    const hashFile = path.join(dir, "test-programs-after.json");
    if (!judgeOnly) fs.writeFileSync(hashFile, `${JSON.stringify(hashTestPrograms(f.jobs))}\n`);
    f = { ...f, imageNow: json(hashFile) };
    for (const j of f.jobs) { const pid = receiptExtras(j.file).brokerPid; if (Number.isInteger(pid)) roots.set(pid, { from: -Infinity, to: Infinity }); }
    const lockHeldMs = lockHeldMsOf(f.log);
    const noSendInTree = f.processGaps.length === 0 && !f.starts.some((s) => programName(s.program) === "rustright" && s.args?.[0] === "cargo");
    const jobs = noSendInTree ? [] : f.jobs.filter((j) => !Number.isFinite(lockHeldMs) || !Number.isFinite(j.submitted) || j.submitted >= lockHeldMs - 1000).map((j) => ({ ...j, ...receiptExtras(j.file) }));
    const run = { ...f, jobs, app: app.name, phase, repo: app.repo, launchExit: code, startMs: Date.parse(l.startedAt), endMs: Date.parse(l.endedAt), lockHeldMs, record: Number.isInteger(l.gatePid) ? runRecordOf(recordsDir, l.gatePid) : null };
    console.log(`  ${app.name} ${phase}: exit ${f.exit}${run.killed ? " (killed)" : ""}, ${Math.round(f.durationMs / 1000)} s, ${jobs.length} broker request(s), ${f.starts.length} program(s)`);
    return run;
  };

  const phases = { first: [], repeat: [], next: [], twice: null, crossGate: null, cacheTamper: null, killRecover: null, callers: null };
  let stoppedEarly = null;
  const runExitOf = (r) => r?.launchExit ?? r?.exit ?? null;
  if (phasesWanted.includes("first")) {
    console.log("phase first: every app at its base commit, together");
    const restoreFirst = [];
    if (!judgeOnly) for (const a of apps) restoreFirst.push(await setAsideStageReceipts(a.repo, a.base, path.join(out, "set-aside", "first-receipts")));
    try {
      const twiceApp = twiceWanted ? apps.find((a) => a.name === twiceAppName) : null;
      const second = twiceApp ? new Promise((r) => setTimeout(r, judgeOnly ? 0 : 3000)).then(() => one(twiceApp, "twice-2", twiceApp.base, { runEnv: firstEnv })) : null;
      phases.first = await Promise.all(apps.map((a) => one(a, "first", a.base, { runEnv: firstEnv })));
      if (second) phases.twice = { first: { ...phases.first.find((r) => r.app === twiceApp.name), phase: "twice-1" }, second: await second };
    } finally { for (const restore of restoreFirst) restore(); }
    const badFirst = phases.first.filter((r) => runExitOf(r) !== 0);
    if (badFirst.length) { stoppedEarly = `phase first: ${badFirst.map((r) => `${r.app} exit ${runExitOf(r)}`).join(", ")}`; console.log(`fail-fast: ${stoppedEarly}; nothing else runs`); }
  }
  if (!stoppedEarly && phasesWanted.includes("repeat")) {
    console.log("phase repeat: the same commits again");
    phases.repeat = await Promise.all(apps.map((a) => one(a, "repeat", a.base)));
    const badRepeat = phases.repeat.filter((r) => runExitOf(r) !== 0 || (r.jobs ?? []).length > 0);
    if (badRepeat.length) { stoppedEarly = `phase repeat: ${badRepeat.map((r) => `${r.app} exit ${runExitOf(r)}, ${(r.jobs ?? []).length} broker job(s)`).join(", ")}`; console.log(`fail-fast: ${stoppedEarly}; nothing else runs`); }
  }

  const resolvedGate = path.resolve(gate);
  const probeApp = apps.find((a) => a.name === twiceAppName) ?? apps[0];

  if (!stoppedEarly && probesWanted.includes("crossGate") && probeApp) {
    console.log("probe crossGate (AA21): same commit under second gate path and altered PKG_CONFIG_PATH");
    const metaFile = path.join(out, "cross-gate-meta.json");
    if (judgeOnly) {
      const meta = json(metaFile);
      if (meta && fs.existsSync(path.join(out, `${probeApp.name}-cross-gate`, "launch.json"))) {
        const run = await one(probeApp, "cross-gate", probeApp.base);
        phases.crossGate = { ...run, differentGate: meta.differentGate, alteredPkgConfig: meta.alteredPkgConfig };
      }
    } else {
      const secondGate = prepareSecondGate(resolvedGate, out, explicitGateSecond);
      const pkgConfigDir = path.join(out, "cross-gate-pkg-config");
      fs.mkdirSync(pkgConfigDir, { recursive: true });
      const crossEnv = { ...env, PKG_CONFIG_PATH: `${env.PKG_CONFIG_PATH ? `${env.PKG_CONFIG_PATH}${path.delimiter}` : ""}${pkgConfigDir}` };
      const differentGate = path.resolve(secondGate) !== resolvedGate;
      const alteredPkgConfig = crossEnv.PKG_CONFIG_PATH !== env.PKG_CONFIG_PATH;
      const restore = await setAsideStageReceipts(probeApp.repo, probeApp.base, path.join(out, "set-aside", "cross-gate-receipts"));
      try {
        const run = await one(probeApp, "cross-gate", probeApp.base, { gatePath: secondGate, runEnv: crossEnv });
        phases.crossGate = { ...run, secondGatePath: path.resolve(secondGate), differentGate, alteredPkgConfig };
        fs.writeFileSync(metaFile, `${JSON.stringify({ secondGatePath: path.resolve(secondGate), differentGate, alteredPkgConfig })}\n`);
      } finally { restore(); }
    }
  }

  if (!stoppedEarly && probesWanted.includes("cacheTamper") && probeApp) {
    console.log("probe cacheTamper (AA17): forecast + unexpected cache miss stops before broker dispatch");
    const metaFile = path.join(out, "cache-tamper-meta.json");
    if (judgeOnly) {
      const meta = json(metaFile);
      if (meta) {
        const hasRun = fs.existsSync(path.join(out, `${probeApp.name}-cache-tamper`, "launch.json"));
        const run = hasRun ? await one(probeApp, "cache-tamper", probeApp.base) : null;
        phases.cacheTamper = { run, row: meta.row ?? null, skipReason: meta.skipReason ?? null };
      }
    } else {
      const storeDir = cacheStoreDir(probeApp.repo);
      const tampered = tamperClassACacheEntry(storeDir, path.join(out, "cache-tamper-held"));
      if (!tampered.row) {
        phases.cacheTamper = { run: null, row: null, skipReason: "the scan store held no passing Class A entry to remove" };
        fs.writeFileSync(metaFile, `${JSON.stringify({ row: null, skipReason: phases.cacheTamper.skipReason })}\n`);
      } else {
        const restoreReceipts = await setAsideStageReceipts(probeApp.repo, probeApp.base, path.join(out, "set-aside", "cache-tamper-receipts"));
        try {
          const run = await one(probeApp, "cache-tamper", probeApp.base);
          phases.cacheTamper = { run, row: tampered.row };
          fs.writeFileSync(metaFile, `${JSON.stringify({ row: tampered.row })}\n`);
        } finally {
          tampered.restore();
          restoreReceipts();
        }
      }
    }
  }

  if (!stoppedEarly && probesWanted.includes("killRecover") && probeApp) {
    console.log("probe killRecover (AA19): kill live gate run and verify next ordinary run recovers");
    const metaFile = path.join(out, "kill-recover-meta.json");
    if (judgeOnly) {
      const meta = json(metaFile);
      if (fs.existsSync(path.join(out, `${probeApp.name}-kill-killed`, "launch.json"))) {
        const killed = await one(probeApp, "kill-killed", probeApp.base, { killedFlag: () => meta?.killed === true });
        const after = fs.existsSync(path.join(out, `${probeApp.name}-kill-after`, "launch.json"))
          ? await one(probeApp, "kill-after", probeApp.base) : null;
        phases.killRecover = { killed, after };
      }
    } else {
      const restoreReceipts = await setAsideStageReceipts(probeApp.repo, probeApp.base, path.join(out, "set-aside", "kill-recover-receipts"));
      try {
        let wasKilled = false;
        let timer = null;
        const onStart = ({ child, record, out: runDir }) => {
          timer = setInterval(() => {
            let logText = "";
            try { logText = fs.readFileSync(path.join(runDir, "gate.log"), "utf8"); } catch { logText = ""; }
            if (/snapshot lock held|executor:/i.test(logText)) {
              clearInterval(timer);
              setTimeout(() => {
                if (child.exitCode === null && child.signalCode === null) {
                  wasKilled = true;
                  let historicalEvents = [];
                  try { historicalEvents = exportWindowsProcesses(new Date(Date.parse(record.startedAt) - 2000).toISOString(), new Date().toISOString()).events ?? []; } catch { historicalEvents = []; }
                  killTree(child.pid, { historicalEvents });
                }
              }, 300);
            }
          }, 150);
        };
        const killed = await one(probeApp, "kill-killed", probeApp.base, { lockName: `${probeApp.name}-kill.launch.lock`, onStart, killedFlag: () => wasKilled });
        if (timer) clearInterval(timer);
        fs.writeFileSync(metaFile, `${JSON.stringify({ killed: wasKilled })}\n`);
        const after = await one(probeApp, "kill-after", probeApp.base, { lockName: `${probeApp.name}-kill.launch.lock` });
        phases.killRecover = { killed, after };
      } finally { restoreReceipts(); }
    }
  }

  if (!stoppedEarly && probesWanted.includes("callers") && probeApp) {
    console.log("probe callers (AA20): every repository caller of rightkit-gate");
    const callersFile = path.join(out, "callers-result.json");
    if (judgeOnly) {
      phases.callers = json(callersFile);
    } else {
      const rightkitSha = commit ?? git(repoRoot, ["rev-parse", "HEAD"]);
      const where = (c) => (c.repo === "rightkit" ? { dir: repoRoot, sha: rightkitSha } : { dir: probeApp.repo, sha: probeApp.next });
      phases.callers = await judgeCallers(APP_CALLERS, repoRoot, { run: (c, cArgs) => { const w = where(c); return runGateFor(gate, w.dir, cArgs, w.sha, { env }); } });
      fs.writeFileSync(callersFile, `${JSON.stringify(phases.callers, null, 2)}\n`);
      console.log(`  AA20 ${phases.callers.verdict}: ${phases.callers.why}`.slice(0, 600));
    }
  }

  if (!stoppedEarly && phasesWanted.includes("next")) {
    console.log("phase next: every app at its next commit, together");
    const restoreNext = [];
    if (!judgeOnly) for (const a of apps) restoreNext.push(await setAsideStageReceipts(a.repo, a.next, path.join(out, "set-aside", "next-receipts")));
    try { phases.next = await Promise.all(apps.map((a) => one(a, "next", a.next))); }
    finally { for (const restore of restoreNext) restore(); }
  }

  const windowRecord = await windows.stop();
  const cpuRecord = cpu.stop();
  const brokerPid = Number(opt("--broker-pid")) || json(path.join(managed, "state", "runtime-activation.json"))?.owner?.pid || null;
  if (brokerPid) roots.set(brokerPid, { from: -Infinity, to: Infinity });
  const ours = ownerTracer({ events, baseline: Array.isArray(windowRecord?.baseline) ? windowRecord.baseline : null, roots, continuous });
  const touchedMemo = new Map();
  const appOf = (run) => apps.find((a) => a.name === run.app);
  const touchedOf = (run) => { if (!touchedMemo.has(run.app)) { try { touchedMemo.set(run.app, touchedWorkspaces(run.repo, appOf(run).base, appOf(run).next)); } catch { touchedMemo.set(run.app, null); } } return touchedMemo.get(run.app); };
  const workspaceOf = () => (job) => { const w = groupOf(job, hostTarget).workspace; return typeof w === "string" && !/^[a-z]:\//i.test(plain(w)) && !w.startsWith("/") ? w : null; };
  const sidecarMemo = new Map();
const sidecarBoundOf = (run) => { const key = `${run.app}:${run.commit}`; if (!sidecarMemo.has(key)) { try { sidecarMemo.set(key, sidecarBoundCratesAt(run.repo, run.commit)); } catch { sidecarMemo.set(key, null); } } return sidecarMemo.get(key); };
const verdict = judge({ phases, cfg, host: { hostTarget, windows: windowRecord, cpu: cpuRecord, ours, touchedOf, workspaceOf, sidecarBoundOf } });
  const allRuns = [
    ...phases.first,
    ...phases.repeat,
    ...phases.next,
    ...(phases.twice ? [phases.twice.second] : []),
    ...(phases.crossGate ? [phases.crossGate] : []),
    ...(phases.cacheTamper?.run ? [phases.cacheTamper.run] : []),
    ...(phases.killRecover?.killed ? [phases.killRecover.killed] : []),
    ...(phases.killRecover?.after ? [phases.killRecover.after] : []),
  ];
  const killRecoverIds = new Set((phases.killRecover?.killed?.jobs ?? []).map((j) => json(j.file)?.id).filter(Boolean));
  const claimsById = new Map();
  for (const r of allRuns) for (const j of r.jobs ?? []) {
    const doc = json(j.file); const c = doc ? claimOf(doc) : null;
    if (c && !claimsById.has(c.id)) claimsById.set(c.id, { ...c, killRecover: killRecoverIds.has(c.id) });
  }
  // A building run served from the cache sent nothing to the broker: its proof is the signed receipts of the jobs whose results it reused (GC-A34).
  const decisionsDir = path.join(managed, "runs", "rightkit-class-b-decisions");
  for (const r of [...phases.first, ...phases.next]) {
    const store = cacheStoreDir(r.repo);
    const storeDirs = store ? [store, store.replace(/-v4$/, "")] : [];
    for (const c of reusedClaimsOf({ decisionsDir, storeDirs, commit: r.commit, fromMs: r.startMs, toMs: r.endMs, brokerDigest: pin?.brokerDigest })) if (!claimsById.has(c.id)) claimsById.set(c.id, c);
  }
  const claims = [...claimsById.values()];
  fs.mkdirSync(path.join(out, "job-claims"), { recursive: true });
  for (const c of claims) fs.writeFileSync(path.join(out, "job-claims", `${c.id}.json`), c.bytes);
  const sealedSha256 = sealedOfGatePath(resolvedGate);
  if (sealedSha256) {
    const m = /[\\/]trusted-gates[\\/](?:candidates[\\/])?([0-9a-f]{64})[\\/]/i.exec(resolvedGate);
    if (m) {
      const folder = resolvedGate.slice(0, m.index + m[0].length - 1);
      fs.mkdirSync(path.join(out, "gate-seal"), { recursive: true });
      for (const [from, to] of [[`${folder}.manifest.txt`, "manifest.txt"], [path.join(folder, "trusted-gate-source.json"), "trusted-gate-source.json"]]) {
        try { fs.copyFileSync(from, path.join(out, "gate-seal", to)); } catch {  }
      }
    }
  }
  const judgeFiles = appJudgeFileHashes(judgeDir);
  const runnerCopies = appJudgeFileHashes(here);
  const judgeFilesAreRunners = Object.keys(judgeFiles).every((name) => judgeFiles[name] !== null && judgeFiles[name] === runnerCopies[name]);
  const appsMissing = cfg.apps.map((a) => a.name).filter((name) => !apps.some((a) => a.name === name));
  const notAdmissible = [
    ...(judgeFilesAreRunners ? [] : [`the judge ran from ${here}, but the verdict names the files of ${judgeDir}, which are not the same bytes`]),
    ...(tier !== HOST_PROMOTION_TIER && appsMissing.length ? [`the run left out ${appsMissing.join(", ")} of the configured apps`] : []),
    ...(claims.length ? [] : ["no broker job ran and no reused result names a signed broker receipt, so nothing proves the work went through this host's broker"]),
  ];
  for (const why of notAdmissible) console.log(`not a pass: ${why}`);
  const requiredLines = tier === HOST_PROMOTION_TIER ? [...HOST_PROMOTION_LINE_IDS] : LINES.map((l) => l.id);
  const pass = notAdmissible.length === 0 && requiredLines.every((id) => verdict.lines[id]?.status === "pass");
  const lite = (r) => r && ({ app: r.app, phase: r.phase, dir: r.dir, commit: r.commit, exit: r.exit, killed: r.killed === true, durationMs: r.durationMs, jobs: (r.jobs ?? []).length, queuedMsMax: Math.max(0, ...(r.jobs ?? []).map((j) => j.queueMs ?? 0)), rebuiltUnits: (r.jobs ?? []).reduce((n, j) => n + (j.rebuilt ?? 0), 0), record: r.record?.status ?? null });
  const probes = {
    crossGate: phases.crossGate ? { secondGatePath: phases.crossGate.secondGatePath ?? null, differentGate: phases.crossGate.differentGate, alteredPkgConfig: phases.crossGate.alteredPkgConfig, run: lite(phases.crossGate) } : null,
    cacheTamper: phases.cacheTamper ? { row: phases.cacheTamper.row ?? null, skipReason: phases.cacheTamper.skipReason ?? null, run: lite(phases.cacheTamper.run) } : null,
    killRecover: phases.killRecover ? { killed: lite(phases.killRecover.killed), after: lite(phases.killRecover.after) } : null,
    callers: phases.callers ?? null,
  };
  const record = {
    schema: APP_ACCEPTANCE_VERDICT_SCHEMA, tier, requiredLines, runId, at: new Date().toISOString(), host, hostname: os.hostname(), platform: process.platform,
    commit, tree, repoRoot, pass, notAdmissible, accepted: verdict.accepted,
    gate: { path: resolvedGate, sealedSha256 }, judgeFiles, judgeFilesFrom: judgeDir, judgeFilesAreRunners,
    broker: { enrolledDigest: pin?.brokerDigest ?? null, keyId: pin?.keyId ?? null, host: pin?.host ?? null, pins: path.join(managed, "pins", `broker-${process.platform}.json`) },
    phaseEnv: { first: { [IGNORE_SEALED_ENV]: "1" } },
    jobClaims: "job-claims", gateSeal: "gate-seal",
    jobs: claims.map((c) => ({ requestId: c.id, claimSha256: c.sha256, ...(c.killRecover ? { killRecover: true } : {}), ...(c.reused ? { reused: true } : {}) })),
    managed: path.resolve(managed), client, env: envSet, pathFirst: pathFirst ?? null, config: path.resolve(cfgFile), stage: cfg.stage,
    apps: apps.map((a) => ({ ...a })), lines: Object.fromEntries(LINES.map((l) => [l.id, { line: l.line, words: l.words, ...verdict.lines[l.id] }])),
    runs: allRuns.map(lite), probes,
    windows: { ok: windowRecord?.ok === true, samples: windowRecord?.samples ?? 0, seen: (windowRecord?.seen ?? []).length }, cpuSamples: cpuRecord.samples.length,
  };
  const verdictFile = path.join(out, judgeOnly ? "app-verdict.rejudged.json" : "app-verdict.json");
  fs.writeFileSync(verdictFile, `${JSON.stringify({ ...record, judgedAgain: judgeOnly }, null, 2)}\n`);
  console.log("");
  for (const l of LINES) { const v = verdict.lines[l.id]; console.log(`${l.id} ${v.status.toUpperCase().padEnd(12)} ${l.line}${v.detail ? `\n     ${v.detail}` : ""}`); }
  const counts = Object.values(verdict.lines).reduce((c, v) => ({ ...c, [v.status]: (c[v.status] ?? 0) + 1 }), {});
  console.log(`\n${record.pass ? "ACCEPTED" : "NOT ACCEPTED"} (tier ${tier}; required ${requiredLines.length}: ${requiredLines.filter((id) => verdict.lines[id]?.status !== "pass").join(", ") || "all pass"}): ${counts.pass ?? 0} of ${LINES.length} pass, ${counts.fail ?? 0} fail, ${counts["not measured"] ?? 0} not measured (${verdictFile})`);
  process.exit(record.pass ? 0 : 1);
}

if (invokedDirectly(import.meta.url)) main().catch((e) => { console.error(`app-acceptance-run: ${e?.stack ?? e}`); process.exit(2); });
