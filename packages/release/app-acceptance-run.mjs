#!/usr/bin/env node
// Runs the real-app acceptance (app-acceptance.json) against a gate and a broker and prints the twenty-one-line verdict (app-acceptance-lines.mjs).
//
//   node app-acceptance-run.mjs --out <folder> --gate <rightkit-gate.mjs> --managed <managed data root>
//        [--config <app-acceptance.json>] [--apps heardright,coderight,pulse] [--phases first,repeat,next] [--no-twice]
//        [--gate-second <rightkit-gate.mjs>] [--no-probes] [--probes crossGate,cacheTamper,killRecover,callers]
//        [--rustright <client>] [--env NAME=VALUE]... [--path-first <dir>] [--broker-pid <pid>] [--plan]
//
// It launches the apps of the config together at `base` (phase first; the `twiceApp` is launched a second time at once), again at `base` (repeat),
// then at `next`, plus the acceptance probes (crossGate for AA21, cacheTamper for AA17, killRecover for AA19, callers for AA20).
// Every launch goes through acceptance-launch.mjs, so each run leaves launch.json, gate.log, the process record and the receipt listing.
// `--plan` prints what would be launched and exits. Verdicts come from app-acceptance-lines.mjs; this file decides nothing.
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { execFileSync, spawn } from "./background-process.mjs";
import { cacheStoreDir, launch } from "./acceptance-launch.mjs";
import { factsOfRun, groupOf } from "./acceptance-cases.mjs";
import { programName, verifierArgv } from "./acceptance-lines.mjs";
import { judge, LINES } from "./app-acceptance-lines.mjs";
import { claimOf, sealedOfGatePath } from "./receipt-claim.mjs";
import { APP_ACCEPTANCE_VERDICT_SCHEMA, appJudgeFileHashes } from "./app-acceptance-admission.mjs";
import { APP_CALLERS, judgeCallers, runGateFor } from "./acceptance-callers.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const ALL_PROBES = Object.freeze(["crossGate", "cacheTamper", "killRecover", "callers"]);
const plain = (p) => String(p ?? "").replace(/^\\\\\?\\/, "").replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
const git = (repo, args) => String(execFileSync("git", ["-C", repo, ...args], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], maxBuffer: 256 * 1024 * 1024 })).trim();
// Windows PowerShell writes UTF-8 with a byte-order mark; JSON.parse refuses it, which read as "the watcher wrote no record" on 30 November.
const json = (file) => { try { return JSON.parse(fs.readFileSync(file, "utf8").replace(/^\uFEFF/, "")); } catch { return null; } };
const cpuSamplesOf = (file) => { let text = ""; try { text = fs.readFileSync(file, "utf8"); } catch { text = ""; } return { samples: text.split(/\r?\n/).slice(1).map((l) => Number(/,"?(-?[\d.]+)"?\s*$/.exec(l)?.[1])).filter(Number.isFinite) }; };
const moveAside = (from, to) => { if (!fs.existsSync(from)) return false; fs.mkdirSync(path.dirname(to), { recursive: true }); fs.renameSync(from, to); return true; };

/** The broker client to verify receipts with when none is named: the installed runtime's, else `rustright` from PATH. */
export function defaultClient(managed, platform = process.platform, exists = fs.existsSync) {
  const installed = path.join(managed, "runtime-current", platform === "win32" ? "rustright.exe" : "rustright");
  return exists(installed) ? installed : "rustright";
}
/** When the run got its repository's snapshot, from the gate's own line; NaN when it never did. A run that waited in line did nothing before this moment. */
export function lockHeldMsOf(log) {
  const at = /^(\S+Z)\s+(?:rightkit-gate: )?snapshot lock held\b/m.exec(String(log ?? ""))?.[1];
  return at ? Date.parse(at) : NaN;
}

// ---- what a commit touches ------------------------------------------------------------------------------------------------------------------------------

/** The Cargo workspace directories of a commit (the directories that hold a Cargo.lock), posix, "." for the root. */
export function workspacesAt(repo, commit, run = git) {
  return run(repo, ["ls-tree", "-r", "--name-only", commit]).split("\n").filter((p) => /(^|\/)Cargo\.lock$/.test(p)).map((p) => (p.includes("/") ? p.slice(0, p.lastIndexOf("/")) : ".")).sort();
}
/** Crates whose Tauri config at `commit` declares bundle.externalBin (sidecar-bound: their build needs staged sidecars first), read from the commit itself, never from gate reporting. */
export function sidecarBoundCratesAt(repo, commit, run = git) {
  const files = run(repo, ["ls-tree", "-r", "--name-only", commit]).split("\n").filter(Boolean);
  const manifests = new Set(files.filter((p) => /(^|\/)Cargo\.toml$/.test(p)));
  const bound = new Set();
  for (const conf of files.filter((p) => /(^|\/)(tauri\.conf\.json|tauri\.conf\.json5|Tauri\.toml)$/.test(p))) {
    let body = ""; try { body = run(repo, ["show", `${commit}:${conf}`]); } catch { continue; }
    let hasExternalBin = false;
    try { const parsed = JSON.parse(body); const list = parsed?.bundle?.externalBin ?? parsed?.tauri?.bundle?.externalBin; hasExternalBin = Array.isArray(list) && list.length > 0; } catch { hasExternalBin = /(^|[\s{,"'])externalBin["']?\s*[:=]\s*\[\s*["']/.test(body); }
    if (!hasExternalBin) continue;
    // nearest Cargo.toml at the config's directory or above it names the bound crate
    const dirs = []; for (let d = conf.includes("/") ? conf.slice(0, conf.lastIndexOf("/")) : "."; ; d = d.includes("/") ? d.slice(0, d.lastIndexOf("/")) : ".") { dirs.push(d); if (d === ".") break; }
    for (const dir of dirs) {
      const manifest = dir === "." ? "Cargo.toml" : `${dir}/Cargo.toml`;
      if (!manifests.has(manifest)) continue;
      let text = ""; try { text = run(repo, ["show", `${commit}:${manifest}`]); } catch { break; }
      const name = /\[package\][^[]*?^name\s*=\s*"([^"]+)"/m.exec(text)?.[1];
      if (name) bound.add(name);
      break;
    }
  }
  return bound;
}
/** Every directory a workspace compiles from: itself and each `path = "..."` dependency its manifests name, followed to the end. */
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
/** The workspaces of `next` that the change from `base` touches: a changed file under one of a workspace's source directories, or a toolchain or Cargo configuration file at or above it. */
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

// ---- watchers and process kill --------------------------------------------------------------------------------------------------------------------------

const windowsProcesses = () => {
  try {
    const text = execFileSync("powershell", ["-NoProfile", "-NonInteractive", "-Command", "Get-CimInstance Win32_Process | ForEach-Object { '{0} {1} {2}' -f $_.ProcessId, $_.ParentProcessId, $_.CreationDate.ToUniversalTime().ToString('o') }"], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] });
    return text.split(/\r?\n/).filter(Boolean).map((l) => { const [pid, ppid, t] = l.trim().split(" "); return { pid: Number(pid), ppid: Number(ppid), startMs: Date.parse(t) }; }).filter((p) => Number.isInteger(p.pid) && Number.isInteger(p.ppid) && Number.isFinite(p.startMs));
  } catch { return null; }
};

/** Ends the gate and every child process started under it. */
export const killTree = (pid) => {
  if (process.platform !== "win32") { try { process.kill(pid, "SIGKILL"); } catch { /* already gone */ } return; }
  const before = windowsProcesses();
  const root = before?.find((p) => p.pid === pid) ?? null;
  const since = root ? root.startMs - 1000 : Date.now() - 24 * 3600 * 1000;
  const tree = new Set([pid]);
  const grow = (list) => { let grew = true; while (grew) { grew = false; for (const p of list) if (!tree.has(p.pid) && tree.has(p.ppid) && p.startMs >= since) { tree.add(p.pid); grew = true; } } };
  grow(before ?? []);
  try { execFileSync("taskkill", ["/PID", String(pid), "/T", "/F"], { stdio: "ignore" }); } catch { /* already gone */ }
  const deadline = Date.now() + 10_000;
  while (Date.now() < deadline) {
    const live = windowsProcesses();
    if (!live) return;
    grow(live);
    const left = live.filter((p) => tree.has(p.pid) && p.startMs >= since);
    if (!left.length) return;
    for (const p of left) { try { execFileSync("taskkill", ["/PID", String(p.pid), "/T", "/F"], { stdio: "ignore" }); } catch { /* already gone */ } }
  }
};

/** Whole-host processor use, one sample a second (Windows: typeperf). `stop()` returns `{ samples }`. */
export function startCpuSampler(file) {
  if (process.platform !== "win32") return { stop: () => ({ samples: [] }) };
  let child = null;
  try { fs.rmSync(file, { force: true }); child = spawn("typeperf", ["\\Processor(_Total)\\% Processor Time", "-si", "1", "-f", "CSV", "-o", file, "-y"], { stdio: "ignore" }); } catch { child = null; }
  return { stop: () => { try { child?.kill(); } catch { /* gone */ } return cpuSamplesOf(file); } };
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
/**
 * Says whether a process belongs to the runs: true when its chain of parents reaches one of `roots` (the gates this run launched, the broker), false when the
 * chain ends elsewhere, null when the record cannot say.
 */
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
/** The hash each signed test program has on disk now, by plain path; a program that is gone has no entry. Taken straight after a run, before anything rebuilds. */
export function hashTestPrograms(jobs) {
  const out = {};
  for (const j of jobs) for (const exe of Array.isArray(j.testExecutables) ? j.testExecutables : []) {
    const f = typeof exe === "string" ? exe : exe?.path; if (typeof f !== "string") continue;
    try { out[plain(f)] = crypto.createHash("sha256").update(fs.readFileSync(f.replace(/^\\\\\?\\/, ""))).digest("hex"); } catch { /* gone: no entry, and the judge says so */ }
  }
  return out;
}
/**
 * Records every top-level window that becomes visible while it runs (Windows only), sampled ten times a second, in a hidden PowerShell. `stop()` returns its
 * record, `{ ok, samples, seen }`, or `{ ok: false, problem }`.
 */
export function startWindowWatch(dir) {
  if (process.platform !== "win32") return { stop: async () => ({ ok: false, problem: "no window watcher on this platform" }) };
  const out = path.join(dir, "windows.json"); const stopFile = path.join(dir, "windows.stop"); const script = path.join(dir, "window-watch.ps1");
  fs.rmSync(out, { force: true }); fs.rmSync(stopFile, { force: true }); fs.writeFileSync(script, WINDOW_WATCH);
  let child = null; let problem = null;
  try { child = spawn("powershell.exe", ["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", `& ([scriptblock]::Create((Get-Content -Raw -LiteralPath '${script.replace(/'/g, "''")}'))) -Out '${out.replace(/'/g, "''")}' -Stop '${stopFile.replace(/'/g, "''")}'`], { stdio: "ignore" }); child.on("error", (e) => { problem = e.message; }); }
  catch (e) { problem = e.message; }
  return {
    stop: async () => {
      try { fs.writeFileSync(stopFile, "stop"); } catch { /* the watcher is ended below */ }
      for (let i = 0; i < 100 && !fs.existsSync(out); i++) await new Promise((r) => setTimeout(r, 100));
      try { child?.kill(); } catch { /* gone */ }
      return json(out) ?? { ok: false, problem: problem ?? "the watcher wrote no record" };
    },
  };
}

// ---- one run's facts and probe helpers ------------------------------------------------------------------------------------------------------------------

/** The fields of a receipt the fixture judge does not read: when the job's process started, what held it in the queue, what Cargo rebuilt, why it was cancelled, and its adapter. */
export function receiptExtras(file) {
  const doc = json(file); if (!doc) return {};
  const d = doc.provenance?.payload && typeof doc.provenance.payload === "object" ? { ...doc, ...doc.provenance.payload } : doc;
  const time = (v) => { const t = Date.parse(v); return Number.isFinite(t) ? t : NaN; };
  const blockers = (d.scheduler?.blockers ?? []).map((b) => (typeof b === "string" ? b : b?.reason ?? b?.kind ?? JSON.stringify(b)));
  const cancellation = d.cancellation ?? d.result?.cancellation ?? null;
  return {
    spawned: time(d.scheduler?.spawnedAt), blockers, rebuilt: Number.isFinite(Number(d.attribution?.rebuilt?.count)) && d.attribution?.rebuilt ? Number(d.attribution.rebuilt.count) : null,
    cancelReason: d.cancelReason ?? cancellation?.cancelReason ?? null, cancelRequester: cancellation?.requester ?? null,
    adapter: d.stage?.source === "adapter" ? d.stage.name : d.request?.kind === "adapter" ? d.request.adapter ?? "adapter" : null, lane: d.lane ?? null,
    brokerPid: d.broker?.pid ?? null, jobPid: d.processOwnership?.pid ?? null,
  };
}
/** The run record the gate wrote for the process `pid` (run-record.mjs), or null. */
export function runRecordOf(recordsDir, pid) {
  let names = []; try { names = fs.readdirSync(recordsDir).filter((n) => n.endsWith(`-${pid}.json`)).sort(); } catch { return null; }
  return names.length ? json(path.join(recordsDir, names[names.length - 1])) : null;
}

/** Prepares a second gate copy under `out` when `--gate-second` is not supplied, so AA21 uses a distinct `RUSTRIGHT_CALLING_GATE`. */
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
    fs.cpSync(nm, path.join(destRoot, "node_modules"), { recursive: true, dereference: true });
    return path.join(destRoot, "node_modules", "@rightkit", "release", "bin", "rightkit-gate.mjs");
  }
  fs.cpSync(pkgRoot, destRoot, { recursive: true, dereference: true });
  return path.join(destRoot, "bin", "rightkit-gate.mjs");
}

/** Temporarily moves stage receipts for `(repo, commit)` aside so probes exercise Class A/B lookup rather than short-circuiting. */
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

/** Temporarily moves one cached Class A deterministic row's store file(s) aside for the AA17 cache-tamper probe. */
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
    console.error("usage: app-acceptance-run.mjs --out <dir> --gate <rightkit-gate.mjs> --managed <data root> [--config <file>] [--apps a,b] [--phases first,repeat,next] [--no-twice] [--gate-second <path>] [--no-probes] [--probes list] [--rustright <client>] [--env NAME=VALUE] [--path-first <dir>] [--broker-pid <pid>] [--plan]");
    process.exit(2);
  }
  const cfgFile = opt("--config") ?? path.join(here, "app-acceptance.json");
  const cfg = JSON.parse(fs.readFileSync(cfgFile, "utf8"));
  const wantApps = opt("--apps")?.split(",") ?? null;
  const phasesWanted = opt("--phases")?.split(",") ?? ["first", "repeat", "next"];
  const twiceWanted = !argv.includes("--no-twice") && phasesWanted.includes("first");
  const noProbes = argv.includes("--no-probes");
  const probesWanted = noProbes ? [] : (opt("--probes")?.split(",").filter(Boolean) ?? (phasesWanted.includes("first") ? [...ALL_PROBES] : []));
  const explicitGateSecond = opt("--gate-second");
  const client = opt("--rustright") ?? defaultClient(managed);
  const judgeOnly = argv.includes("--judge-only");
  const env = { ...process.env };
  const envSet = {};
  for (const pair of all("--env")) { const i = String(pair).indexOf("="); if (i > 0) { env[pair.slice(0, i)] = pair.slice(i + 1); envSet[pair.slice(0, i)] = pair.slice(i + 1); } }
  const pathFirst = opt("--path-first");
  if (pathFirst) { const key = Object.keys(env).find((k) => k.toLowerCase() === "path") ?? "PATH"; env[key] = `${pathFirst}${path.delimiter}${env[key] ?? ""}`; }
  const receiptsDir = path.join(managed, "rightkit-build-control", "receipts");
  const snapshotsRoot = path.join(managed, "snapshots");
  const recordsDir = path.join(managed, "runs", "records");
  const apps = cfg.apps.filter((a) => !wantApps || wantApps.includes(a.name)).map((a) => {
    const repo = a.repo[process.platform]; if (!repo) throw new Error(`${a.name} has no checkout for ${process.platform}`);
    const base = git(repo, ["rev-parse", `${a.base}^{commit}`]);
    const next = git(repo, ["rev-parse", `${a.next}^{commit}`]);
    return { name: a.name, repo, base, baseTree: git(repo, ["rev-parse", `${base}^{tree}`]), next, nextTree: git(repo, ["rev-parse", `${next}^{tree}`]) };
  });
  const repoRoot = path.resolve(here, "../..");
  let commit = opt("--commit"); let tree = opt("--tree");
  if (!commit) { try { commit = git(repoRoot, ["rev-parse", "HEAD^{commit}"]); } catch { commit = null; } }
  if (commit && !tree) { try { tree = git(repoRoot, ["rev-parse", `${commit}^{tree}`]); } catch { tree = null; } }
  const runId = crypto.randomBytes(32).toString("hex");
  const host = process.platform === "win32" ? "dell" : process.platform === "darwin" ? "mac" : "linux";
  const hostTarget = process.platform === "win32" ? "x86_64-pc-windows-msvc" : process.platform === "darwin" ? (process.arch === "arm64" ? "aarch64-apple-darwin" : "x86_64-apple-darwin") : "x86_64-unknown-linux-gnu";
  console.log(`app acceptance: gate ${gate}\n  managed ${managed}\n  stage ${cfg.stage}; phases ${phasesWanted.join(", ")}${twiceWanted ? `; ${cfg.twiceApp} launched twice in the first phase` : ""}; probes ${probesWanted.length ? probesWanted.join(", ") : "none"}${explicitGateSecond ? `; second gate ${explicitGateSecond}` : ""}`);
  for (const a of apps) console.log(`  ${a.name}: ${a.repo} base ${a.base.slice(0, 12)} next ${a.next.slice(0, 12)}`);
  if (argv.includes("--plan")) { console.log("plan only; nothing launched"); return; }
  fs.mkdirSync(out, { recursive: true });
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
  const one = async (app, phase, runCommit, { gatePath = gate, runEnv = env, lockName = `${app.name}-${phase}.launch.lock`, onStart = null, killedFlag = () => false } = {}) => {
    const dir = path.join(out, `${app.name}-${phase}`);
    const code = judgeOnly ? (json(path.join(dir, "launch.json"))?.exit ?? null)
      : await launch({ out: dir, commit: runCommit, kind: cfg.stage, receiptsDir, repo: app.repo, gate: gatePath, lock: path.join(out, lockName), gateArgs: ["--to", cfg.stage], env: runEnv, snapshotsRoot, managedRoot: managed, onStart });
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
  if (phasesWanted.includes("first")) {
    console.log("phase first: every app at its base commit, together");
    const twiceApp = twiceWanted ? apps.find((a) => a.name === cfg.twiceApp) : null;
    const second = twiceApp ? new Promise((r) => setTimeout(r, judgeOnly ? 0 : 3000)).then(() => one(twiceApp, "twice-2", twiceApp.base)) : null;
    phases.first = await Promise.all(apps.map((a) => one(a, "first", a.base)));
    if (second) phases.twice = { first: { ...phases.first.find((r) => r.app === twiceApp.name), phase: "twice-1" }, second: await second };
  }
  if (phasesWanted.includes("repeat")) {
    console.log("phase repeat: the same commits again");
    phases.repeat = await Promise.all(apps.map((a) => one(a, "repeat", a.base)));
  }

  const resolvedGate = path.resolve(gate);
  const probeApp = apps.find((a) => a.name === cfg.twiceApp) ?? apps[0];

  if (probesWanted.includes("crossGate") && probeApp) {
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

  if (probesWanted.includes("cacheTamper") && probeApp) {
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

  if (probesWanted.includes("killRecover") && probeApp) {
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
        const onStart = ({ child, out: runDir }) => {
          timer = setInterval(() => {
            let logText = "";
            try { logText = fs.readFileSync(path.join(runDir, "gate.log"), "utf8"); } catch { logText = ""; }
            if (/snapshot lock held|executor:/i.test(logText)) {
              clearInterval(timer);
              setTimeout(() => {
                if (child.exitCode === null && child.signalCode === null) { wasKilled = true; killTree(child.pid); }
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

  if (probesWanted.includes("callers") && probeApp) {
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

  if (phasesWanted.includes("next")) {
    console.log("phase next: every app at its next commit, together");
    phases.next = await Promise.all(apps.map((a) => one(a, "next", a.next)));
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
  const claimsById = new Map();
  for (const r of allRuns) for (const j of r.jobs ?? []) {
    const doc = json(j.file); const c = doc ? claimOf(doc) : null;
    if (c && !claimsById.has(c.id)) claimsById.set(c.id, c);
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
        try { fs.copyFileSync(from, path.join(out, "gate-seal", to)); } catch { /* admission names anything missing */ }
      }
    }
  }
  const hasNullLimit = Object.values(cfg.limitsMs ?? {}).some((m) => Object.values(m ?? {}).some((v) => v === null));
  const baselineUnmeasured = hasNullLimit && verdict.lines.AA14?.status === "not measured";
  const pass = LINES.every((l) => (l.id === "AA14" ? (verdict.lines[l.id]?.status === "pass" || baselineUnmeasured) : verdict.lines[l.id]?.status === "pass"));
  const lite = (r) => r && ({ app: r.app, phase: r.phase, dir: r.dir, commit: r.commit, exit: r.exit, killed: r.killed === true, durationMs: r.durationMs, jobs: (r.jobs ?? []).length, queuedMsMax: Math.max(0, ...(r.jobs ?? []).map((j) => j.queueMs ?? 0)), rebuiltUnits: (r.jobs ?? []).reduce((n, j) => n + (j.rebuilt ?? 0), 0), record: r.record?.status ?? null });
  const probes = {
    crossGate: phases.crossGate ? { secondGatePath: phases.crossGate.secondGatePath ?? null, differentGate: phases.crossGate.differentGate, alteredPkgConfig: phases.crossGate.alteredPkgConfig, run: lite(phases.crossGate) } : null,
    cacheTamper: phases.cacheTamper ? { row: phases.cacheTamper.row ?? null, skipReason: phases.cacheTamper.skipReason ?? null, run: lite(phases.cacheTamper.run) } : null,
    killRecover: phases.killRecover ? { killed: lite(phases.killRecover.killed), after: lite(phases.killRecover.after) } : null,
    callers: phases.callers ?? null,
  };
  const record = {
    schema: APP_ACCEPTANCE_VERDICT_SCHEMA, runId, at: new Date().toISOString(), host, hostname: os.hostname(), platform: process.platform,
    commit, tree, pass, baselineUnmeasured, accepted: verdict.accepted,
    gate: { path: resolvedGate, sealedSha256 }, judgeFiles: appJudgeFileHashes(here),
    jobClaims: "job-claims", gateSeal: "gate-seal",
    jobs: claims.map((c) => ({ requestId: c.id, claimSha256: c.sha256 })),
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
  console.log(`\n${record.pass ? "ACCEPTED" : "NOT ACCEPTED"}: ${counts.pass ?? 0} of ${LINES.length} pass, ${counts.fail ?? 0} fail, ${counts["not measured"] ?? 0} not measured (${verdictFile})`);
  process.exit(record.pass ? 0 : 1);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main().catch((e) => { console.error(`app-acceptance-run: ${e?.stack ?? e}`); process.exit(2); });
