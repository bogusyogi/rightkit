import { invokedDirectly } from "./invoked-directly.mjs";
import { execFileSync, spawn } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const LAUNCH_SCHEMA = "rightkit.acceptance-launch/3";
const here = path.dirname(fileURLToPath(import.meta.url));
const mono = () => process.hrtime.bigint().toString();
const alive = (pid) => { if (!Number.isInteger(pid) || pid <= 0) return false; try { process.kill(pid, 0); return true; } catch (e) { return e.code === "EPERM"; } };
const sha256 = (b) => crypto.createHash("sha256").update(b).digest("hex");

export function takeLaunchLock(file, holder, { isAlive = alive, fsApi = fs } = {}) {
  fsApi.mkdirSync(path.dirname(file), { recursive: true });
  const create = () => { try { fsApi.writeFileSync(file, `${JSON.stringify(holder)}
`, { flag: "wx" }); return true; } catch (e) { if (e.code !== "EEXIST") throw e; return false; } };
  if (create()) return { previous: null };
  let held = null; try { held = JSON.parse(fsApi.readFileSync(file, "utf8")); } catch { held = null; }
  let written = 0; try { written = Math.trunc(fsApi.statSync(file).mtimeMs * 1000); } catch { written = 0; }
  if (held && isAlive(held.pid)) return { refused: `run ${held.runId} (pid ${held.pid}) holds ${file}` };
  const identity = `${held?.runId ?? "unreadable"}.${held?.pid ?? 0}.${written}`.replace(/[^\w.-]/g, "_");
  const claim = `${file}.successor.${identity}`;
  try { fsApi.writeFileSync(claim, `${JSON.stringify({ runId: holder.runId, pid: holder.pid })}
`, { flag: "wx" }); }
  catch (e) { if (e.code === "EEXIST") return { refused: `another launcher already claimed the successor of ${held?.runId ?? "the unreadable holder"} (${path.basename(claim)})` }; throw e; }
  let now = null; try { now = JSON.parse(fsApi.readFileSync(file, "utf8")); } catch { now = null; }
  if (now && isAlive(now.pid) && now.runId !== held?.runId) return { refused: `run ${now.runId} (pid ${now.pid}) holds ${file}` };
  const aside = `${file}.dead.${identity}`;
  try { fsApi.renameSync(file, aside); } catch (e) { if (e.code === "ENOENT") return { refused: `${file} was taken over before this launcher moved it` }; throw e; }
  if (!create()) return { refused: `another launcher created ${file} after the dead holder was moved aside` };
  return { previous: held ? { runId: held.runId ?? null, out: held.out ?? null, pid: held.pid ?? null, reclaimed: true } : { runId: null, out: null, pid: null, reclaimed: true, unreadable: true } };
}

export function fingerprintOf({ repo, commit, run = execFileSync, platform = process.platform }) {
  const probe = (cmd, args) => { try { return String(run(cmd, args, { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"], windowsHide: true, timeout: 20_000 })).trim().split(/\r?\n/)[0]; } catch { return null; } };
  const gateCodeTree = probe("git", ["-C", repo, "rev-parse", `${commit}:packages/release`]);
  const tools = Object.fromEntries([["rustc", ["-vV"]], ["rustfmt", ["--version"]], ["cargo", ["--version"]], ["cargo-deny", ["--version"]], ["pnpm", ["--version"]], ["git", ["--version"]]].map(([c, a]) => [c, probe(c, a)]));
  return { gateCodeTree, node: process.version, platform, tools };
}
const complete = (f) => !!f && f.gateCodeTree !== null && Object.values(f.tools ?? {}).every((v) => typeof v === "string") && typeof f.node === "string";
export const sameFingerprint = (a, b) => complete(a) && complete(b) && JSON.stringify(a) === JSON.stringify(b);

const XML_ENTITIES = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'" };
const unxml = (s) => String(s).replace(/&#x([0-9a-f]+);/gi, (_, h) => String.fromCodePoint(Number.parseInt(h, 16))).replace(/&#(\d+);/g, (_, d) => String.fromCodePoint(Number(d))).replace(/&(amp|lt|gt|quot|apos);/g, (_, n) => XML_ENTITIES[n]);
export function descendantPidsFromEvents(rootPid, events = []) {
  const starts = (events ?? []).filter((e) => e?.id === 4688 && Number.isInteger(e.pid)).sort((a, b) => Date.parse(a.time) - Date.parse(b.time));
  const tree = new Set([rootPid]);
  let grew = true;
  while (grew) {
    grew = false;
    for (const e of starts) if (!tree.has(e.pid) && tree.has(e.ppid)) { tree.add(e.pid); grew = true; }
  }
  return tree;
}

export function openDescendantStarts(events = [], rootPid) {
  const sorted = [...(events ?? [])].filter((e) => e?.id === 4688 || e?.id === 4689).sort((a, b) => Date.parse(a.time) - Date.parse(b.time));
  const starts = [];
  for (const e of sorted) {
    if (e.id === 4688) starts.push({ pid: e.pid, ppid: e.ppid, at: Date.parse(e.time), end: null });
    else {
      const open = [...starts].reverse().find((s) => s.pid === e.pid && s.end === null && s.at <= Date.parse(e.time));
      if (open) open.end = Date.parse(e.time);
    }
  }
  const tree = descendantPidsFromEvents(rootPid, events);
  return starts.filter((s) => tree.has(s.pid) && s.end === null);
}

export function parseWevtutilEvents(text) {
  const out = [];
  for (const m of String(text).matchAll(/<Event[ >][\s\S]*?<\/Event>/g)) {
    const x = m[0];
    const id = /<EventID[^>]*>(\d+)<\/EventID>/.exec(x); const rec = /<EventRecordID>(\d+)<\/EventRecordID>/.exec(x); const time = /<TimeCreated[^>]*SystemTime=['"]([^'"]+)['"]/.exec(x);
    const data = {};
    for (const d of x.matchAll(/<Data Name=['"]([^'"]+)['"]\s*(?:\/>|>([\s\S]*?)<\/Data>)/g)) data[d[1]] = d[2] === undefined || d[2] === "" ? null : unxml(d[2]);
    out.push({ id: id ? Number(id[1]) : null, recordId: rec ? Number(rec[1]) : null, time: time ? time[1] : null, data });
  }
  return out;
}
export function exportWindowsProcesses(from, to, { run = execFileSync } = {}) {
  const problems = []; let oldest; let newest; let all;
  const wev = (args) => run("wevtutil.exe", ["qe", "Security", ...args, "/f:xml"], { encoding: "utf8", windowsHide: true, maxBuffer: 1024 * 1024 * 1024 });
  try {
    oldest = parseWevtutilEvents(wev(["/c:1", "/rd:false"]))[0]?.time ?? null;
    newest = parseWevtutilEvents(wev(["/c:1", "/rd:true"]))[0]?.time ?? null;
    all = parseWevtutilEvents(wev([`/q:*[System[TimeCreated[@SystemTime>='${from}' and @SystemTime<='${to}']]]`]));
  }
  catch (e) { return { kind: "windows-security", from, to, newest: null, continuous: false, events: [], problems: [`the Security log could not be read (${String(e.stderr || e.message).trim().split(/\r?\n/)[0]})`] }; }
  const ids = all.map((e) => e.recordId).filter(Number.isInteger).sort((a, b) => a - b);
  const continuous = all.every((e) => Number.isInteger(e.recordId)) && (ids.length <= 1 || ids[ids.length - 1] - ids[0] + 1 === ids.length);
  const raw = { oldest, newest, continuous, records: ids.length, events: all.filter((e) => e.id === 4688 || e.id === 4689) };
  if (!(Date.parse(raw?.oldest) <= Date.parse(from))) problems.push(`the Security log's oldest event (${raw?.oldest}) is newer than the run's start, so events may have been overwritten`);
  if (raw?.continuous !== true) problems.push(`the Security log's record ids have a break inside the run's window (${raw?.records ?? "?"} records), so a start or exit may have been lost`);
  if (!(Date.parse(raw?.newest) >= Date.parse(to) - 5000) && !(Date.parse(raw?.newest) >= Date.parse(from))) problems.push(`the Security log's newest event (${raw?.newest}) is older than the run's window`);
  const hex = (v) => (typeof v === "string" && /^0x[0-9a-f]+$/i.test(v) ? Number.parseInt(v, 16) : typeof v === "string" && /^\d+$/.test(v) ? Number(v) : typeof v === "number" ? v : null);
  const events = (Array.isArray(raw?.events) ? raw.events : raw?.events ? [raw.events] : []).map((e) => e.id === 4688
    ? { id: 4688, time: e.time, pid: hex(e.data.NewProcessId), ppid: hex(e.data.ProcessId), exe: e.data.NewProcessName, commandLine: e.data.CommandLine ?? null }
    : { id: 4689, time: e.time, pid: hex(e.data.ProcessId), exe: e.data.ProcessName, exit: hex(e.data.Status) });
  const bad = events.filter((e) => !Number.isInteger(e.pid) || !Number.isFinite(Date.parse(e.time)) || (e.id === 4688 && !Number.isInteger(e.ppid)));
  if (bad.length) problems.push(`${bad.length} event(s) have no usable process id, parent or time`);
  const noLine = events.filter((e) => e.id === 4688 && (e.commandLine === null || e.commandLine === undefined) && /[\\/]/.test(String(e.exe ?? "")));
  if (noLine.length) problems.push(`${noLine.length} start event(s) of programs carry no command line (ProcessCreationIncludeCmdLine_Enabled is off?; first: ${noLine[0].exe})`);
  return { kind: "windows-security", from, to, newest: raw?.newest ?? null, continuous: raw?.continuous === true, events, problems };
}

export function parsePsTable(text) {
  const rows = [];
  for (const line of String(text ?? "").split(/\r?\n/)) {
    const m = /^\s*(\d+)\s+(\d+)\s+(.*)$/.exec(line);
    if (m) rows.push({ pid: Number(m[1]), ppid: Number(m[2]), cmd: m[3] });
  }
  return rows;
}

// An unprivileged process record for Mac and Linux (no eslogger, no sudo): `ps` is read straight after the spawn, every
// intervalMs while the gate runs and once after it exits, and each program found under the gate's pid is written as the
// exec/exit lines processesFromEslogger reads. A program that starts and ends between two reads is not seen.
export function startPosixProcessTree({ rootPid, launcherPid = process.pid, startedAt, argv = [], cwd = null, run = execFileSync, intervalMs = 25 }) {
  const events = [{ event: "exec", pid: rootPid, ppid: launcherPid, path: process.execPath, args: [process.execPath, ...argv], cwd, time: startedAt }];
  const open = new Map();
  let polls = 0; let failures = 0; let firstFailure = null; let timer = null;
  const at = (stamp) => new Date(stamp).toISOString();
  const closeAt = (pid, stamp) => { const o = open.get(pid); events.push({ event: "exit", pid, status: null, time: at(Math.max(stamp, o.execMs)) }); open.delete(pid); };
  const poll = (stamp = Date.now()) => {
    polls += 1;
    let rows;
    // ps shows a program that has ended but not yet been reaped as "(name)"; it is gone, not a new program (Linux marks it "<defunct>").
    try { rows = parsePsTable(run("ps", ["-axo", "pid=,ppid=,args="], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"], maxBuffer: 64 * 1024 * 1024, windowsHide: true })).filter((r) => !/^\([^\s)]*\)$/.test(r.cmd.trim()) && !/<defunct>$/.test(r.cmd.trim())); }
    catch (e) { failures += 1; firstFailure ??= String(e?.stderr || e?.message || e).trim().split(/\r?\n/)[0]; return; }
    const byPid = new Map(rows.map((r) => [r.pid, r]));
    const kids = new Map();
    for (const r of rows) { if (!kids.has(r.ppid)) kids.set(r.ppid, []); kids.get(r.ppid).push(r); }
    const live = new Map();
    // A program already recorded and still running stays in the tree when its parent has gone and it was handed to init.
    const queue = [rootPid, ...[...open.keys()].filter((pid) => byPid.get(pid)?.cmd === open.get(pid).cmd)];
    while (queue.length) for (const r of kids.get(queue.shift()) ?? []) if (r.pid !== rootPid && !live.has(r.pid)) { live.set(r.pid, r); queue.push(r.pid); }
    for (const pid of open.keys()) if (!live.has(pid) && byPid.get(pid)?.cmd === open.get(pid).cmd) live.set(pid, byPid.get(pid));
    for (const [pid, o] of [...open]) { const r = live.get(pid); if (!r || r.cmd !== o.cmd) closeAt(pid, stamp); }
    for (const [pid, r] of live) {
      if (open.has(pid)) continue;
      const tokens = r.cmd.trim().split(/\s+/);
      const parentMs = open.get(r.ppid)?.execMs ?? Date.parse(startedAt);
      const execMs = Math.max(stamp, parentMs);
      open.set(pid, { cmd: r.cmd, execMs });
      events.push({ event: "exec", pid, ppid: r.ppid, path: tokens[0] ?? "", args: tokens, cwd: null, time: at(execMs) });
    }
  };
  poll();
  timer = setInterval(() => poll(), intervalMs);
  const stop = () => { if (timer) { clearInterval(timer); timer = null; } };
  return {
    stop,
    finish({ endedAt, code }) {
      stop();
      poll(Date.parse(endedAt));
      for (const pid of [...open.keys()]) closeAt(pid, Date.parse(endedAt));
      events.push({ event: "exit", pid: rootPid, status: code ?? null, time: endedAt });
      const to = at(Math.max(Date.now(), Date.parse(endedAt)) + 2000);
      const problems = failures ? [`ps could not be read on ${failures} of ${polls} reads (${firstFailure})`] : [];
      return { kind: "posix-process-tree", from: at(Date.parse(startedAt) - 2000), to, newest: to, continuous: failures === 0, events, problems };
    },
  };
}

export const kindOf = (gateArgs) => { const i = gateArgs.indexOf("--to"); return i < 0 ? "check" : gateArgs[i + 1] ?? null; };

export function listFolder(dir, { cap = 200_000 } = {}) {
  if (!dir) return null;
  try { if (!fs.existsSync(dir)) return {}; } catch { return null; }
  const out = {}; let n = 0;
  const walk = (d, rel) => {
    for (const e of fs.readdirSync(d, { withFileTypes: true })) {
      const r = rel ? `${rel}/${e.name}` : e.name; const f = path.join(d, e.name);
      if (e.isDirectory()) walk(f, r);
      else if (e.isFile()) { n += 1; if (n > cap) throw new Error("too many files"); const st = fs.statSync(f); out[r] = [st.size, Math.trunc(st.mtimeMs)]; }
    }
  };
  try { walk(dir, ""); } catch { return null; }
  return out;
}
export function cacheStoreDir(repo, _env = null, run = execFileSync) {
  try { const common = String(run("git", ["-C", repo, "rev-parse", "--git-common-dir"], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"], windowsHide: true })).trim(); return common ? path.join(path.resolve(repo, common), "rightkit-gate-cache-v4") : null; } catch { return null; }
}
export function statSnapshots(root, sinceMs, { cap = 200_000, entries = null } = {}) {
  if (!root) return { root: null, dirs: {}, known: false };
  let names; try { names = (entries ?? fs.readdirSync(root, { withFileTypes: true })).filter((e) => e.isDirectory()); } catch { return { root, dirs: {}, known: false }; }
  const dirs = {}; let total = 0; let known = true;
  for (const e of names) {
    let st; try { st = fs.statSync(path.join(root, e.name)); } catch { known = false; continue; }
    const files = listFolder(path.join(root, e.name), { cap: cap - total });
    if (files === null) { dirs[e.name] = null; known = false; continue; }
    total += Object.keys(files).length; dirs[e.name] = files;
  }
  return { root, dirs, known };
}

export async function launch({ out, commit, kind = null, receiptsDir, limits = null, lanes = null, repo = process.cwd(), gate = path.join(here, "bin", "rightkit-gate.mjs"), lock = null, gateArgs = [], env = process.env, spawnImpl = spawn, host = os.hostname(), exportProcesses = null, platform = process.platform, fingerprint = null, snapshotsRoot = null, onStart = null, managedRoot = null }) {
  if (!out || !/^[0-9a-f]{40}$/.test(String(commit ?? "")) || !receiptsDir) throw new Error("launch needs --out, a full --commit sha and --receipts");
  const derived = kindOf(gateArgs);
  if (kind !== null && kind !== derived) throw new Error(`--kind ${kind} does not match the stage the gate is asked for (--to ${derived}); the time limit is chosen by what is run`);
  const before = path.join(out, "before"); fs.mkdirSync(before, { recursive: true });
  const runId = crypto.randomBytes(32).toString("hex");
  const dir = path.dirname(path.resolve(out)); const lockFile = lock ?? path.join(dir, "acceptance-launch.lock"); const lastFile = path.join(dir, "acceptance-launch.last.json");
  const taken = takeLaunchLock(lockFile, { runId, pid: process.pid, out: path.resolve(out), startedAt: new Date().toISOString() });
  if (taken.refused) { process.stderr.write(`acceptance-launch: refused: ${taken.refused}; nothing started\n`); return 3; }
  let limitMs = null; let limitsSha256 = null;
  if (limits) { const body = fs.readFileSync(limits); limitsSha256 = sha256(body); const v = JSON.parse(body.toString("utf8"))[`${host}/${derived}`]; limitMs = Number.isFinite(v) ? v : null; }
  if (lanes !== null) throw new Error("the launcher no longer sets the gate's lanes: they are this host's cores");
  const laneCount = typeof os.availableParallelism === "function" ? os.availableParallelism() : os.cpus().length;
  let last = null; try { last = JSON.parse(fs.readFileSync(lastFile, "utf8")); } catch { last = null; }
  const fp = fingerprint ?? fingerprintOf({ repo, commit, platform });
  const baseline = last ? { commit: last.commit ?? null, out: last.out ?? null, runId: last.runId ?? null, exit: last.exit ?? null, signal: last.signal ?? null, stable: sameFingerprint(last.fingerprint, fp) } : null;
  const previous = taken.previous ?? (last ? { runId: last.runId ?? null, out: last.out ?? null, pid: null, reclaimed: false, fromLastRun: true, exit: last.exit ?? null, signal: last.signal ?? null } : null);
  const list = (d) => { try { return fs.readdirSync(d).filter((n) => n.endsWith(".json")); } catch { return []; } };
  fs.writeFileSync(path.join(before, "receipts.txt"), `${list(receiptsDir).join("\n")}\n`);
  for (const stale of ["cache-store-after.json", "snapshot-stat.json"]) fs.rmSync(path.join(out, stale), { force: true });
  const storeDir = cacheStoreDir(repo); const storeBefore = listFolder(storeDir);
  let snapRootEarly = snapshotsRoot; if (snapRootEarly === null) { try { snapRootEarly = (await import("./snapshot.mjs")).snapshotRoot({ platform, env }); } catch { snapRootEarly = null; } }
  const managed = managedRoot ?? (snapRootEarly ? path.dirname(snapRootEarly) : null);
  const verdictDir = managed ? path.join(managed, "class-a-verdicts") : null; const decisionDir = managed ? path.join(managed, "runs", "rightkit-class-a-decisions") : null;
  const sideBefore = { verdicts: listFolder(verdictDir), decisions: listFolder(decisionDir) };
  fs.writeFileSync(path.join(before, "side-folders.json"), `${JSON.stringify({ verdictDir, decisionDir, ...sideBefore })}\n`);
  fs.writeFileSync(path.join(before, "cache-store.json"), `${JSON.stringify({ dir: storeDir, files: storeBefore })}\n`);
  const files = { log: path.join(out, "gate.log"), launch: path.join(out, "launch.json") };
  const args = [gate, ...gateArgs, "--commit", commit];
  const snapRoot = snapRootEarly;
  const record = { schema: LAUNCH_SCHEMA, runId, commit, kind: derived, host, gate: { path: path.resolve(repo, gate), args }, launcherPid: process.pid, gatePid: null, lanes: laneCount, lanesSource: "this host's cores, the gate's own default; nothing is handed to the gate", limitMs, limitsSha256, receiptsDir: path.resolve(receiptsDir), snapshotsRoot: snapRoot, fingerprint: fp, baseline, startedAt: null, startMono: null, endedAt: null, endMono: null, exit: null, signal: null, previous };
  const save = () => fs.writeFileSync(files.launch, `${JSON.stringify(record, null, 2)}\n`);
  const logFd = fs.openSync(files.log, "a");
  record.startedAt = new Date().toISOString(); record.startMono = mono();
  const child = spawnImpl(process.execPath, args, { cwd: repo, windowsHide: true, stdio: ["ignore", logFd, logFd], env: (() => { const e = { ...env }; for (const k of Object.keys(e)) if (/^(RK_GATE_JOBS|RK_GATE_CACHE_DIR)$/i.test(k)) delete e[k]; return e; })() });
  record.gatePid = Number.isInteger(child.pid) ? child.pid : null;
  const posixTree = !exportProcesses && (platform === "darwin" || platform === "linux") && record.gatePid !== null ? startPosixProcessTree({ rootPid: record.gatePid, startedAt: record.startedAt, argv: args, cwd: repo }) : null;
  save();
  if (typeof onStart === "function") { try { onStart({ child, record: { ...record }, out }); } catch {  } }
  const forward = (sig) => { try { child.kill(sig); } catch {  } };
  process.on("SIGINT", forward); process.on("SIGTERM", forward);
  let code; let signal;
  try { [code, signal] = await new Promise((resolve) => { child.once("error", () => resolve([null, null])); child.once("exit", (c, s) => resolve([c, s])); }); }
  finally { posixTree?.stop(); }
  process.off("SIGINT", forward); process.off("SIGTERM", forward);
  record.endedAt = new Date().toISOString(); record.endMono = mono(); record.exit = code; record.signal = signal ?? null;
  const posixRecord = posixTree ? posixTree.finish({ endedAt: record.endedAt, code }) : null;
  const rootEntries = (() => { try { return snapRoot ? fs.readdirSync(snapRoot, { withFileTypes: true }) : null; } catch { return null; } })();
  const locksNow = (d) => (rootEntries === null ? null : rootEntries.map((e) => e.name).filter((n) => n.endsWith(".lock")).map((n) => path.join(d, n)));
  const seenLocks = snapRoot ? locksNow(snapRoot) : null;
  record.afterRun = { observedAt: new Date().toISOString(), locks: seenLocks ?? [], locksKnown: seenLocks !== null, rootAlive: alive(record.gatePid) };
  const storeAfter = listFolder(storeDir);
  fs.writeFileSync(path.join(out, "cache-store-after.json"), `${JSON.stringify({ dir: storeDir, files: storeAfter })}\n`);
  const sideAfter = { verdicts: listFolder(verdictDir), decisions: listFolder(decisionDir) };
  const verdictHashes = {}; let hashedAll = true;
  for (const [i, name] of Object.keys(sideAfter.verdicts ?? {}).entries()) {
    if (i >= 5000 || (sideAfter.verdicts[name]?.[0] ?? 0) > 4 * 1024 * 1024) { hashedAll = false; continue; }
    try { verdictHashes[name] = crypto.createHash("sha256").update(fs.readFileSync(path.join(verdictDir, name))).digest("hex"); } catch { hashedAll = false; }
  }
  fs.writeFileSync(path.join(out, "side-folders-after.json"), `${JSON.stringify({ verdictDir, decisionDir, ...sideAfter, verdictHashes, verdictHashesComplete: hashedAll })}\n`);
  const changed = storeBefore && storeAfter ? Object.keys(storeAfter).filter((k) => !storeBefore[k] || storeBefore[k][0] !== storeAfter[k][0] || storeBefore[k][1] !== storeAfter[k][1]).sort() : null;
  const rowOfFile = (name) => { try { const d = JSON.parse(fs.readFileSync(path.join(storeDir, name), "utf8")); return typeof d?.row?.id === "string" ? d.row.id : typeof d?.id === "string" ? d.id : null; } catch { return null; } };
  const cratesOfFile = (name) => { try { const d = JSON.parse(fs.readFileSync(path.join(storeDir, name), "utf8")); if (Array.isArray(d?.row?.crates)) return d.row.crates.map(String); let units = null; try { const text = String(d?.row?.raw?.inputs ?? "null"); units = JSON.parse(text.slice(0, text.lastIndexOf("}") + 1) || "null")?.units;  } catch { units = null; } if (Array.isArray(units) && units.length) return [...new Set(units.map((u) => String(Array.isArray(u) ? u[0] : u).split(":").pop()))];  const words = String(d?.row?.command ?? "").split(/\s+/); const out = []; words.forEach((w, i) => { if ((w === "-p" || w === "--package") && words[i + 1]) out.push(words[i + 1]); }); return out.length ? [...new Set(out)] : null; } catch { return null; } };
  fs.writeFileSync(path.join(out, "cache-written.json"), `${JSON.stringify(changed === null ? null : changed.map((name) => ({ name, row: rowOfFile(name), crates: cratesOfFile(name) })))}\n`);
  const snaps = rootEntries === null ? { root: snapRoot, dirs: {}, known: false } : statSnapshots(snapRoot, Date.parse(record.startedAt), { entries: rootEntries });
  fs.writeFileSync(path.join(out, "snapshot-stat.json"), `${JSON.stringify(snaps)}\n`);
  record.cacheStore = { dir: storeDir, beforeKnown: storeBefore !== null, afterKnown: storeAfter !== null }; record.snapshotStat = { root: snaps.root, folders: Object.keys(snaps.dirs), known: snaps.known };
  save();
  try { fs.closeSync(logFd); } catch {  }
  if (!exportProcesses && platform === "win32") await new Promise((resolve) => setTimeout(resolve, 2000));
  const from = new Date(Date.parse(record.startedAt) - 2000).toISOString();
  let exported;
  if (exportProcesses) exported = exportProcesses(from, new Date(Date.now() + 2000).toISOString());
  else if (posixRecord) exported = posixRecord;
  else if (platform === "win32") {
    const deadline = Date.now() + 30_000;
    for (;;) {
      exported = exportWindowsProcesses(from, new Date(Date.now() + 2000).toISOString());
      const open = record.gatePid ? openDescendantStarts(exported.events ?? [], record.gatePid) : [];
      if (!open.length || Date.now() >= deadline) break;
      await new Promise((resolve) => setTimeout(resolve, 1000));
    }
  } else exported = { kind: null, from, to: new Date(Date.now() + 2000).toISOString(), newest: null, continuous: false, events: [], problems: [`no process record is collected on ${platform} yet (eslogger on the Mac)`] };
  fs.writeFileSync(path.join(out, "processes.json"), `${JSON.stringify(exported)}\n`);
  const tmp = `${lastFile}.${process.pid}.tmp`; fs.writeFileSync(tmp, `${JSON.stringify({ runId, out: path.resolve(out), commit, fingerprint: fp, host, endedAt: record.endedAt, exit: code, signal: signal ?? null })}\n`); fs.renameSync(tmp, lastFile);
  try { const held = JSON.parse(fs.readFileSync(lockFile, "utf8")); if (held.runId === runId) fs.rmSync(lockFile, { force: true }); } catch {  }
  return code ?? (signal ? 128 + (os.constants.signals[signal] ?? 0) : 1);
}

if (invokedDirectly(import.meta.url)) {
  const argv = process.argv.slice(2); const cut = argv.indexOf("--");
  const own = cut < 0 ? argv : argv.slice(0, cut); const gateArgs = cut < 0 ? [] : argv.slice(cut + 1);
  const opt = (name) => { const i = own.indexOf(name); return i < 0 ? null : own[i + 1]; };
  if (gateArgs.includes("--commit")) { console.error("acceptance-launch: the launcher owns --commit; give it before --"); process.exit(2); }
  launch({ out: opt("--out"), commit: opt("--commit"), kind: opt("--kind"), receiptsDir: opt("--receipts"), limits: opt("--limits"), repo: opt("--repo") ?? process.cwd(), gate: opt("--gate") ?? undefined, lock: opt("--lock"), gateArgs })
    .then((code) => process.exit(code), (e) => { console.error(`acceptance-launch: ${e.message}`); process.exit(2); });
}
