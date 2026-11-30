// Reading a gate run's own records, for the real-app acceptance (app-acceptance-run.mjs, app-acceptance-lines.mjs; Adrian, 30 Nov 2026: "acceptance
// should be based on a combination of HR, CR and pulse actual apps being built"). This file holds no test and no verdict: the twelve-line fixture
// acceptance that lived here (GC-A27, 20 to 29 Nov 2026) is removed. What is left reads what a run leaves behind and takes nothing from the gate's own
// reporting: the operating system's record of every program the run started (Windows Security events 4688/4689, macOS eslogger), the broker's signed
// receipts, the gate's state on disk as the launcher copied it before and after, and the launcher's own record (acceptance-launch.mjs).
// The file keeps its name because the broker installer names it when it checks which files judged a gate (rustright trusted_gate.rs APP_JUDGE_FILES).
import fs from "node:fs";
import path from "node:path";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { enumerateRows } from "./acceptance-rows.mjs";
const short = (s) => String(s).slice(0, 12);

// ---- reading the records ---------------------------------------------------------------------------------------------------------------------------
const ISO = /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?Z$/;
const timeOf = (s) => (typeof s === "string" && ISO.test(s) ? Date.parse(s) : NaN);

/**
 * A process start as the program it really ran (Council CV-1 F-4, F-22). A Windows `cmd /c <string>` start is decoded by cmd's own rules
 * (https://learn.microsoft.com/windows-server/administration/windows-commands/cmd): with `/s`, the first and last quote of the string are
 * removed and the rest is left as it is; without `/s`, a string that begins with a quote loses it and its closing partner. Then the program
 * is the quoted head or the first word, the arguments are the words after it, and a caret outside quotes escapes the next character. A
 * string this reader cannot resolve to one plain command (several commands, redirection, variables, quotes left in the arguments) is marked
 * `ambiguous`, never guessed. A shell-string start (execSync: the whole line in cmd, no args) is read the same way.
 * Returns { program, args, cwd, wrapped, ambiguous }.
 */
export function decodeStart(entry) {
  let program = String(entry.cmd ?? ""); let args = (entry.args ?? []).map(String);
  let ambiguous = false; let intended = null;
  const line = (() => {
    if (/(^|[\\/])cmd(\.exe)?$/i.test(program)) {
      const c = args.findIndex((a) => /^\/c$/i.test(a));
      if (c < 0) return null;
      let s = args.slice(c + 1).join(" ").trim();
      const slashS = args.slice(0, c).some((a) => /^\/s$/i.test(a));
      const a = s.indexOf('"'); const b = s.lastIndexOf('"');
      // Without /s, exactly one pair of quotes and no special character keeps its quotes (cmd's first rule); otherwise the pair is removed.
      const kept = !slashS && a === 0 && (s.match(/"/g) ?? []).length === 2 && !/[&<>()@^|]/.test(s);
      // When a removed pair does not wrap the whole string, the quotes that held a spaced program path together are consumed and the path
      // is split at its space: cmd's own reading of that is not one plain command.
      if (!kept && (slashS || a === 0) && a >= 0 && b > a && !(a === 0 && b === s.length - 1)) {
        ambiguous = true;
        // The call the string was written as: its quoted head the program and its words, as written, the arguments. It is held against the
        // run's other starts (frozen case gate 5): a call written twice is a repeat, however cmd then reads the second copy.
        const w = /^"([^"]+)"(?:\s+(.*))?$/.exec(s);
        if (w && !/["&|<>%]/.test(w[2] ?? "")) intended = { program: w[1], args: (w[2] ?? "").split(/\s+/).filter(Boolean) };
      }
      if (kept) return s;
      if (slashS) { if (a >= 0 && b > a) s = s.slice(0, a) + s.slice(a + 1, b) + s.slice(b + 1); }
      else if (s.startsWith('"')) { if (b > 0) s = s.slice(1, b) + s.slice(b + 1); }
      return s;
    }
    if (!args.length && /\s/.test(program.trim())) return program.trim();
    return null;
  })();
  if (line === null) return { program, args, cwd: String(entry.cwd ?? ""), wrapped: false, ambiguous: false };
  const m = /^"([^"]+)"(?:\s+(.*))?$/.exec(line) ?? /^([^\s"]+)(?:\s+(.*))?$/.exec(line);
  if (!m) return { program: line, args: [], cwd: String(entry.cwd ?? ""), wrapped: true, ambiguous: true };
  program = m[1]; const rest = m[2] ?? "";
  if (/["&|<>%]/.test(rest.replace(/\^./g, ""))) ambiguous = true;
  args = rest.split(/\s+/).filter(Boolean).map((a) => a.replace(/\^(.)/g, "$1"));
  return { program, args, cwd: String(entry.cwd ?? ""), wrapped: true, ambiguous, intended };
}
const baseOf = (p) => String(p).replaceAll("\\", "/").split("/").pop();
const programName = (p) => baseOf(p).replace(/\.(exe|cmd|bat|com)$/i, "").toLowerCase();

/** cargo's built-in short names (cargo b, c, t, d, r are build, check, test, doc, run); a verb is compared by what it means, never by its spelling. */
const VERB_ALIAS = { b: "build", c: "check", t: "test", d: "doc", r: "run" };
const canonVerb = (v) => (typeof v === "string" ? VERB_ALIAS[v] ?? v : v);
/** The values a cargo flag takes in an argument list: `--package x`, `--package=x`, `-p x`, `-px`. */
const valuesOf = (args, long, short = null) => {
  const out = [];
  for (let i = 0; i < args.length; i += 1) {
    const a = args[i];
    if (a === "--") break;
    if (a === long || (short && a === short)) { if (i + 1 < args.length) out.push(args[(i += 1)]); }
    else if (a.startsWith(`${long}=`)) out.push(a.slice(long.length + 1));
    else if (short && a.startsWith(short) && a.length > short.length && !a.startsWith("--")) out.push(a.slice(short.length));
  }
  return out;
};
/** Windows paths compare without case and without a trailing separator; other paths keep their case (Council CV-1 F-22, F-23). */
const isWin = (p) => /^[a-z]:[\\/]/i.test(p) || String(p).includes("\\");
const dirKey = (p) => { const s = String(p ?? ""); const n = s.replaceAll("\\", "/").replace(/\/+$/, ""); return isWin(s) ? n.toLowerCase() : n; };
/**
 * The Class A tools whose starts are attributable to a row (Council CV-1 F-17): a row id's tool, and whether a start of that program does
 * that row's work. A version or help query is a probe, not the row's work. A row with a workspace in its id (`cargo-deny:app/engine`) is done
 * by a start in that workspace or naming its manifest; a row without one by any non-probe start of the tool.
 */
const TOOLS = { rustfmt: "rustfmt", deny: "cargo-deny", "cargo-deny": "cargo-deny", "cargo-audit": "cargo-audit", shellcheck: "shellcheck", actionlint: "actionlint", oxlint: "oxlint", tsc: "tsc" };
const toolOf = (id) => TOOLS[String(id).split(":")[0]] ?? null;
const isProbe = (args) => args.length > 0 && args.every((a) => /^(--version|-version|-V|--help|-help|-h)$/.test(a));

// ---- the evidence (none of it written by the gate) ----------------------------------------------------------------------------------------------
/**
 * A Windows command line as its program would read it (CommandLineToArgvW / the MSVC runtime rules): whitespace separates arguments outside
 * quotes; `2n` backslashes before a quote are `n` backslashes and the quote toggles quoting; `2n+1` are `n` and a literal quote; `""` inside
 * quotes is a literal quote.
 */
export function parseCommandLine(line) {
  const s = String(line ?? ""); const out = []; let cur = ""; let quoted = false; let any = false;
  for (let i = 0; i < s.length; i += 1) {
    const c = s[i];
    if (c === "\\") { let n = 0; while (s[i] === "\\") { n += 1; i += 1; } if (s[i] === '"') { cur += "\\".repeat(Math.floor(n / 2)); if (n % 2) { cur += '"'; any = true; } else { i -= 1; } } else { cur += "\\".repeat(n); i -= 1; } any = true; continue; }
    if (c === '"') { if (quoted && s[i + 1] === '"') { cur += '"'; i += 1; } else quoted = !quoted; any = true; continue; }
    if (!quoted && /\s/.test(c)) { if (any) { out.push(cur); cur = ""; any = false; } continue; }
    cur += c; any = true;
  }
  if (any) out.push(cur);
  return out;
}

/**
 * Programs as the operating system recorded them, from Windows Security events 4688 (a process created: new pid, creator pid, image path,
 * command line, time) and 4689 (a process exited: pid, image path, exit status, time). Event ids are reused by Windows, so an exit is joined
 * to the latest start of that pid before it. 4688 records no working folder, so `cwd` is null. Returns [{ pid, ppid, exe, args, cwd, start,
 * end, exit }], times in ms.
 */
export function processesFromWindowsEvents(events) {
  const procs = [];
  const sorted = [...(events ?? [])].map((e) => ({ ...e, t: timeOf(e.time) })).filter((e) => Number.isFinite(e.t)).sort((a, b) => a.t - b.t);
  for (const e of sorted) {
    if (e.id === 4688) { const known = typeof e.commandLine === "string" && e.commandLine.trim() !== ""; const argv = known ? parseCommandLine(e.commandLine) : []; procs.push({ pid: e.pid, ppid: e.ppid, exe: String(e.exe ?? ""), args: argv.slice(1), argsKnown: known, cwd: null, start: e.t, end: null, exit: null }); }
    else if (e.id === 4689) { const p = [...procs].reverse().find((x) => x.pid === e.pid && x.end === null && x.start <= e.t); if (p) { p.end = e.t; p.exit = Number.isInteger(e.exit) ? e.exit : null; } }
  }
  return procs;
}
/** Programs from macOS `eslogger exec exit` lines, as normalized by the collector ({ event, pid, ppid, path, args, cwd, time, status }). */
export function processesFromEslogger(lines) {
  return processesFromWindowsEvents((lines ?? []).map((l) => (l.event === "exec" ? { id: 4688, pid: l.pid, ppid: l.ppid, exe: l.path, commandLine: null, time: l.time } : { id: 4689, pid: l.pid, exit: l.status, time: l.time }))).map((p, i, all) => {
    const exec = (lines ?? []).filter((l) => l.event === "exec" && l.pid === p.pid)[all.slice(0, i).filter((q) => q.pid === p.pid).length];
    return exec ? { ...p, args: Array.isArray(exec.args) ? exec.args.slice(1) : p.args, argsKnown: Array.isArray(exec.args), cwd: typeof exec.cwd === "string" ? exec.cwd : null } : p;
  });
}

/**
 * The run's own programs: the gate process the launcher started (its pid, a child of the launcher, started inside the launcher's span) and
 * every program descended from it, each joined to the parent that was running when it started. Returns { root, procs, gaps }.
 */
function runTree(launch, processes, witness) {
  const gaps = []; const all = processes ?? [];
  if (!witness) return { root: null, procs: [], gaps: ["there is no operating-system record of the programs this run started"] };
  gaps.push(...(witness.problems ?? []).map((p) => `the operating-system process record is incomplete: ${p}`));
  const start = timeOf(launch?.startedAt); const end = timeOf(launch?.endedAt);
  if (!(timeOf(witness.from) <= start)) gaps.push("the operating-system process record does not start before the run did");
  if (!Number.isFinite(end)) gaps.push("the launcher never saw the run end, so the process record cannot be shown to cover it");
  else if (!(timeOf(witness.to) >= end)) gaps.push("the operating-system process record ends before the run did");
  // The log itself must have advanced past the run's end when it was read (its newest event), so events cannot be missing from the tail.
  if (witness.continuous !== true) gaps.push("the process record does not show the Security log's records ran without a break across the run, so a lost start or exit is not ruled out");
  if (!Number.isFinite(timeOf(witness.newest))) gaps.push("the process record does not say how far the Security log had advanced when it was read");
  else if (Number.isFinite(end) && timeOf(witness.newest) < end) gaps.push("the Security log's newest event is older than the run's end, so events may not have been written yet");
  if (all.some((p) => !Number.isInteger(p.pid) || !Number.isInteger(p.ppid) || !Number.isFinite(p.start))) gaps.push("the process record holds a start with no usable process id, parent or time");
  const root = all.find((p) => p.pid === launch?.gatePid && p.ppid === launch?.launcherPid && p.start >= start - 1000 && (!Number.isFinite(end) || p.start <= end)) ?? null;
  if (!root) { gaps.push(`the process record has no start of the gate process ${launch?.gatePid ?? "(unknown)"} by its launcher`); return { root: null, procs: [], gaps }; }
  const inTree = new Set([root]); let grew = true;
  while (grew) {
    grew = false;
    for (const p of all) {
      if (inTree.has(p)) continue;
      const parent = [...inTree].filter((q) => q.pid === p.ppid && q.start <= p.start && (q.end === null || q.end >= p.start)).sort((a, b) => b.start - a.start)[0];
      if (parent) { inTree.add(p); grew = true; }
    }
  }
  if (root.end === null) gaps.push("the gate process the launcher started has no recorded exit, so that nothing else ran after it cannot be shown");
  // The Windows console host: the system conhost.exe Windows starts for each console program, with a handle argument and -ForceV1. It exits after the program it serves,
  // and there is one per console child, so it is the operating system's own start, not a program the run chose: it is neither outlived-by nor a repeat.
  const consoleHost = (p) => /\/windows\/system32\/conhost\.exe$/.test(dirKey(p.exe)) && Array.isArray(p.args) && p.args.length > 0 && p.argsKnown !== false && p.args.every((a) => /^(0x[0-9a-f]+|-ForceV[12])$/i.test(String(a)));
  const procs = [...inTree].filter((p) => p !== root && !consoleHost(p)).sort((a, b) => a.start - b.start);
  const open = procs.filter((p) => p.end === null);
  if (open.length) gaps.push(`${open.length} program(s) of the run have no recorded exit (first: ${programName(open[0].exe)})`);
  // A start whose command line the record does not hold is an unknown call, not an empty one: for a tool the lines read arguments of, what it did is not shown.
  const tracked = new Set(["cargo", "rustc", "rustright", ...Object.values(TOOLS)]);
  const blind = procs.filter((p) => p.argsKnown === false && tracked.has(programName(p.exe)));
  if (blind.length) gaps.push(`${blind.length} program(s) of the run that the lines read arguments of have no command line in the process record (first: ${programName(blind[0].exe)}), so what they did is not shown`);
  return { root, procs, gaps };
}

/** A broker job from its signed receipt: only the signed payload is read. Submission time is the signed start less the signed waits. */
function jobOf(r) {
  const p = r?.doc?.provenance?.payload ?? null; const req = p?.request ?? null;
  const argv = Array.isArray(req?.requestedArgv) ? req.requestedArgv.map(String) : null;
  const started = timeOf(p?.startedAt); const t = p?.timingsMs ?? {};
  const waits = ["admission", "queue", "bind"].map((k) => (Number.isFinite(t[k]) ? t[k] : 0)).reduce((a, b) => a + b, 0);
  return {
    file: r.file, verified: r.verified?.ok === true, problems: r.verified?.problems ?? [], jobId: p?.jobId ?? null, argv, cwd: typeof req?.workspace === "string" ? req.workspace : null,
    sub: argv ? cargoVerb(argv) : null, args: argv ? argv.slice(1) : [], gate: p?.gate ?? null, started, ended: timeOf(p?.terminalAt), submitted: Number.isFinite(started) ? started - waits : NaN, queueMs: Number.isFinite(t.queue) ? t.queue : null,
    testExecutables: p?.testExecutables, testExecutablesReason: p?.testExecutablesReason,
    // The signed outcome: status, whether the post-checks ran, and whether the tree was reaped.
    status: typeof p?.result?.status === "string" ? p.result.status : null, postChecksRan: p?.result?.postChecks?.ran ?? null, reaped: p?.result?.reap?.reaped === true,
  };
}

// ---- one run's records -------------------------------------------------------------------------------------------------------------------------------
/** The cargo subcommand of an argument list, reading past global options (+toolchain, -C dir, -Z flag, --config k=v, --manifest-path p, --color when, ...). */
const cargoVerb = (args) => {
  const withValue = new Set(["-C", "-Z", "--config", "--manifest-path", "--color", "--target-dir", "-j", "--jobs", "--message-format", "--profile"]);
  for (let i = 0; i < args.length; i += 1) { const a = String(args[i]); if (a.startsWith("+")) continue; if (withValue.has(a)) { i += 1; continue; } if (a.startsWith("-")) continue; return canonVerb(a); }
  return null;
};
/**
 * The arguments of `rustright verify-receipt` for one receipt: the caller pins the key, key id, host and broker digest (written at the broker's enrollment, not by the gate);
 * the job id, nonce and request digest are the receipt's own signed payload, so the signature, the pinned key and the pinned host and broker digest are what is checked.
 * Null when the payload names no job id, nonce or request digest, or a pin is missing.
 */
export function verifierArgv({ file, body, key, keyId, host, brokerDigest }) {
  let payload = null; try { payload = JSON.parse(body)?.provenance?.payload ?? null; } catch { payload = null; }
  const need = { nonce: payload?.nonce, requestDigest: payload?.requestDigest, jobId: payload?.jobId };
  if (!key || !keyId || !host || !brokerDigest || Object.values(need).some((v) => typeof v !== "string" || v === "")) return null;
  return ["verify-receipt", "--receipt", file, "--public-key", key, "--key-id", keyId, "--host", host, "--broker-digest", brokerDigest, "--nonce", need.nonce, "--request-digest", need.requestDigest, "--job-id", need.jobId];
}

/**
 * A run folder's evidence as judgeRun reads it, gathered from outside the gate: the launcher's record, the process record the launcher exported,
 * the broker receipts that appeared during the run (read once; the verifier is handed those bytes), git at the selected and the baseline commit, the
 * previous launched run's own evidence for what failed, and an independent row inventory when one is given. No gate file is read: no history, no
 * cache entry, no gate output.
 */
export function readRunDir(dir, { repo = null, receiptsDir = null, verify = null, inventoryFile = null } = {}) {
  const text = (p) => { try { return fs.readFileSync(p, "utf8"); } catch { return null; } };
  const json = (p) => { try { return JSON.parse(text(p) ?? "null"); } catch { return null; } };
  const launch = json(path.join(dir, "launch.json"));
  const procsOf = (d) => { const proc = json(path.join(d, "processes.json")); return proc?.kind === "windows-security" ? processesFromWindowsEvents(proc.events) : proc?.kind === "eslogger" ? processesFromEslogger(proc.events) : null; };
  const processes = procsOf(dir); const proc = json(path.join(dir, "processes.json"));
  const receiptsBefore = new Set((text(path.join(dir, "before", "receipts.txt")) ?? "").split(/\r?\n/).filter(Boolean));
  const receiptsOf = (rdir, skip) => {
    const out = []; if (!rdir) return out;
    for (const f of fs.readdirSync(rdir).filter((n) => n.endsWith(".json") && !skip.has(n))) {
      const file = path.join(rdir, f); const body = fs.readFileSync(file);
      let doc = null; try { doc = JSON.parse(body.toString("utf8")); } catch { doc = null; }
      // The verifier is handed these very bytes (a private copy), never the path again: nothing can change between what is verified and what is read.
      out.push({ file, sha256: createHash("sha256").update(body).digest("hex"), doc, verified: verify ? verify(body) : { ok: false, problems: ["no broker key is pinned"] } });
    }
    return out;
  };
  const receipts = receiptsOf(receiptsDir, receiptsBefore);
  // An inventory handed in is an unauthenticated input: the test's own enumeration of the selected tree (acceptance-rows.mjs) always stands, and the file can only add rows or
  // widen a row's files, never remove a row, narrow one, or claim a kind covered. With no repository there is nothing to check it against, and that is said.
  const givenDoc = inventoryFile ? json(inventoryFile) : null;
  const given = givenDoc ? new Map(Object.entries(givenDoc.rows ?? givenDoc)) : null;
  let inventory = given; let inventoryUncovered = given ? [...(Array.isArray(givenDoc.uncovered) ? givenDoc.uncovered : []), "a handed-in inventory file is not authenticated and there is no repository to check it against"] : null; let priorInventory = null;
  let git = null; let prior = null;
  if (repo && launch?.commit) {
    const run = (...a) => execFileSync("git", ["-C", repo, ...a], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], windowsHide: true, maxBuffer: 256 * 1024 * 1024 });
    const blobsOf = (commit) => { try { const tree = run("rev-parse", `${commit}^{tree}`).trim(); const m = new Map(); for (const l of run("ls-tree", "-r", "-z", tree).split("\0")) { const x = /^\d+ blob ([0-9a-f]+)\t(.+)$/.exec(l); if (x) m.set(x[2], x[1]); } return { tree, m }; } catch { return null; } };
    const sel = blobsOf(launch.commit); const base = launch.baseline?.commit ? blobsOf(launch.baseline.commit) : null;
    // The test's own enumeration of the selected tree (acceptance-rows.mjs): the rows a tree states, and the kinds only gate code decides.
    if (base) priorInventory = enumerateRows({ files: base.m, read: (p) => run("cat-file", "-p", `${base.tree}:${p}`) }).rows;
    if (sel) {
      const e = enumerateRows({ files: sel.m, read: (p) => run("cat-file", "-p", `${sel.tree}:${p}`) }); inventory = new Map(e.rows); inventoryUncovered = [...e.uncovered];
      if (given) {
        for (const [id, row] of given) { const own = inventory.get(id); if (own) inventory.set(id, { ...own, files: [...new Set([...(own.files ?? []), ...(Array.isArray(row?.files) ? row.files : [])])] }); else inventory.set(id, row); }
        inventoryUncovered.push("a handed-in inventory file added or widened rows; it cannot remove or narrow any and does not change which kinds are covered");
      }
    }
    if (sel) git = { tree: sel.tree, blobOf: (p) => sel.m.get(String(p).replaceAll("\\", "/")) ?? null, priorBlobOf: base ? (p) => base.m.get(String(p).replaceAll("\\", "/")) ?? null : undefined, readTree: (p) => { const t = run("cat-file", "-p", `${sel.tree}:${p}`); try { return JSON.parse(t); } catch { return t; } } };
  }
  // What failed in the previous launched run, from that run's own evidence: a program of a row's tool that exited non-zero, or a verified broker job
  // that did not succeed. Rows are the inventory's; a row with no such evidence is not marked failed.
  if (launch?.baseline?.out && inventory) {
    // The predecessor's process record counts only when it has events and its own export reported no problem and a continuous log; an empty or failed export is not "nothing failed".
    const pdir = launch.baseline.out; const prevLaunch = json(path.join(pdir, "launch.json")); const pproc = json(path.join(pdir, "processes.json"));
    const pp = pproc && Array.isArray(pproc.events) && pproc.events.length > 0 && (pproc.problems ?? []).length === 0 && pproc.continuous === true ? procsOf(pdir) : null;
    // The predecessor's evidence counts only when its own record is there, names the run the launcher says came before, and ended: otherwise nothing is known of
    // what failed (an empty set would read as "nothing failed").
    if (pp && prevLaunch?.runId && prevLaunch.runId === launch.baseline.runId && Number.isFinite(timeOf(prevLaunch.endedAt))) {
      const failed = new Set(); const unknown = new Set();
      for (const p of pp) {
        const tool = TOOLS[programName(p.exe)] ?? null; if (!tool || isProbe(p.args)) continue;
        const red = p.end !== null && p.exit !== null && p.exit !== 0; const unsure = p.end === null || p.exit === null;
        if (!red && !unsure) continue;
        const ed = valuesOf(p.args, "--edition")[0] ?? null;
        const rows = [...inventory.keys()].filter((id) => toolOf(id) === tool && (tool !== "rustfmt" || ed === null || id.split(":")[1] === ed));
        // One row names its tool's failure; a tool that serves several rows leaves each of them unknown.
        for (const id of rows) (rows.length === 1 && red ? failed : unknown).add(id);
      }
      // The predecessor's signed broker outcomes are not part of the evidence read here, so what happened to any Class B row in it is not known.
      for (const [id, row] of inventory) if (row?.stage === "B") unknown.add(id);
      prior = { failedRows: failed, unknownRows: unknown, runId: prevLaunch.runId };
    }
  }
  // The launcher's own listings: the gate's scan-result store before and after the run, and the stat record of the snapshots at the gate's exit. Nothing in them is a record the gate writes.
  const listing = (p) => { const d = json(p); return d && d.files && typeof d.files === "object" ? d.files : null; };
  const storeBefore = listing(path.join(dir, "before", "cache-store.json")); const storeAfter = listing(path.join(dir, "cache-store-after.json"));
  const cacheStore = storeBefore && storeAfter ? { dir: json(path.join(dir, "cache-store-after.json"))?.dir ?? null, written: Object.keys(storeAfter).filter((k) => !storeBefore[k] || storeBefore[k][0] !== storeAfter[k][0] || storeBefore[k][1] !== storeAfter[k][1]).sort(), removed: Object.keys(storeBefore).filter((k) => !storeAfter[k]).sort() } : null;
  const statDoc = json(path.join(dir, "snapshot-stat.json")); const snapshotStat = statDoc && statDoc.dirs && typeof statDoc.dirs === "object" && statDoc.known === true ? { root: statDoc.root ?? null, dirs: statDoc.dirs } : null;
  return { cacheStore, snapshotStat, launch, processes, witness: proc ? { kind: proc.kind, from: proc.from, to: proc.to, newest: proc.newest, continuous: proc.continuous === true, problems: proc.problems ?? [] } : null, receipts, inventory, priorInventory, inventoryUncovered, prior, git };
}

/**
 * The outside facts of one run, for the case-based decision (acceptance-cases.mjs; Adrian, 2026-11-24, rightkit#1514: "adopt the 12-line evidence table"):
 * the programs of the gate's own process tree as the operating system recorded them, and each broker job from its signed receipt. Nothing the gate wrote is read.
 */
export function runFacts(run) {
  const tree = runTree(run?.launch ?? null, run?.processes ?? null, run?.witness ?? null);
  const starts = tree.procs.map((p) => ({ ...decodeStart({ cmd: p.exe, args: p.args, cwd: p.cwd ?? "" }), exe: p.exe, pid: p.pid, ppid: p.ppid, at: p.start, end: p.end, exit: p.exit, argsKnown: p.argsKnown !== false }));
  // The signed command as the broker ran it (the broker adds --no-run to a test build itself), beside the one the gate asked for.
  const ran = (r) => { const a = r?.doc?.provenance?.payload?.request?.effectiveArgv; return Array.isArray(a) ? a.map(String) : null; };
  return { root: tree.root, gaps: tree.gaps, starts, jobs: (run?.receipts ?? []).map((r) => ({ ...jobOf(r), effectiveArgv: ran(r), status: r?.doc?.provenance?.payload?.result?.status ?? null })) };
}
export { programName, cargoVerb, valuesOf, dirKey, isProbe };
