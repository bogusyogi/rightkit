import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import { spawn as nodeSpawn, spawnSync } from "node:child_process";
import { packageNameOf } from "./crate-results.mjs";
import { testKeyEnv, testProgramEnv } from "../test-env.mjs";
import { recordLockChild } from "../snapshot.mjs";

export function libtestScanner() {
  const st = { started: 0, results: 0, unread: 0, failedWord: false, passed: 0, failed: 0, ignored: 0 };
  let rest = "";
  const line = (raw) => {
    const text = raw.trim();
    if (/^running \d+ tests?$/.test(text)) { st.started += 1; return; }
    if (!text.startsWith("test result:")) return;
    st.results += 1;
    const m = /^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored/.exec(text);
    if (!m) { st.unread += 1; return; }
    if (m[1] === "FAILED") st.failedWord = true;
    st.passed += Number(m[2]); st.failed += Number(m[3]); st.ignored += Number(m[4]);
  };
  return {
    push(chunk) {
      rest += String(chunk);
      let at;
      while ((at = rest.indexOf("\n")) >= 0) { line(rest.slice(0, at)); rest = rest.slice(at + 1); }
      if (rest.length > 8192) rest = rest.slice(0, 4096);
    },
    stats() { if (rest) { line(rest); rest = ""; } return { ...st }; },
  };
}
const scanText = (text) => { const sc = libtestScanner(); sc.push(String(text ?? "")); return sc.stats(); };
const addStats = (a, b) => ({ started: a.started + b.started, results: a.results + b.results, unread: a.unread + b.unread, failedWord: a.failedWord || b.failedWord, passed: a.passed + b.passed, failed: a.failed + b.failed, ignored: a.ignored + b.ignored });

export function libtestSummary(textOrStats) {
  const st = typeof textOrStats === "object" && textOrStats !== null ? textOrStats : scanText(textOrStats);
  const lines = st.results - st.unread;
  return lines ? { passed: st.passed, failed: st.failed, ignored: st.ignored, lines } : null;
}

export function libtestProblem(textOrStats) {
  const st = typeof textOrStats === "object" && textOrStats !== null ? textOrStats : scanText(textOrStats);
  if (st.unread) return `${st.unread} "test result:" line(s) could not be read, so the counts are not known`;
  if (st.failedWord || st.failed) return `its summary reports ${st.failed} failed test(s)${st.failedWord ? " (FAILED)" : ""} although it exited 0`;
  if (st.started > st.results) return `${st.started} test run(s) started and ${st.results} reported a result: the output ended before the summary`;
  return null;
}

const sha256File = (file) => crypto.createHash("sha256").update(fs.readFileSync(file)).digest("hex");

export function stopTree(child, { platform = process.platform, run = spawnSync, kill = (pid, sig) => process.kill(pid, sig), killMs = 10000 } = {}) {
  if (!child?.pid) return { ok: false, detail: "the program has no process id" };
  if (platform === "win32") {
    let r;
    try { r = run("taskkill", ["/T", "/F", "/PID", String(child.pid)], { windowsHide: true, stdio: "ignore", timeout: killMs }); } catch (error) { return { ok: false, detail: `taskkill could not be started (${error.message})` }; }
    if (r?.error) return { ok: false, detail: `taskkill did not finish (${r.error.code ?? r.error.message})` };
    return r?.status === 0 || r?.status === 128 ? { ok: true, detail: "" } : { ok: false, detail: `taskkill exited ${r?.status}` };
  }
  try { kill(-child.pid, "SIGKILL"); return { ok: true, detail: "" }; }
  catch (error) { return error?.code === "ESRCH" ? { ok: true, detail: "" } : { ok: false, detail: `the process group could not be signalled (${error?.code ?? error?.message})` }; }
}

export function treeGone(child, { platform = process.platform, kill = (pid, sig) => process.kill(pid, sig) } = {}) {
  if (platform === "win32") return null;
  try { kill(-child.pid, 0); return false; } catch (error) { return error?.code === "ESRCH"; }
}

function runOne({ file, args, cwd, env, timeoutMs, spawn, platform = process.platform, stop = stopTree, gone = treeGone, record = recordLockChild, reapMs = 15000, pollMs = 100 }) {
  return new Promise((resolve) => {
    let out = ""; let done = false; let timedOut = false; let closed = false; let poll = null;
    const scanOut = libtestScanner(); const scanErr = libtestScanner();
    const finish = (r) => { if (!done) { done = true; clearInterval(poll); resolve({ ...r, output: out.slice(-20000), summary: addStats(scanOut.stats(), scanErr.stats()) }); } };
    const late = `timed out after ${Math.round(timeoutMs / 1000)} s`;
    let child;
    try { child = spawn(file, args, { cwd, env, stdio: ["ignore", "pipe", "pipe"], windowsHide: true, ...(platform === "win32" ? {} : { detached: true }) }); }
    catch (error) { finish({ exit: null, error: String(error.message ?? error) }); return; }
    try { record(child, { platform }); }
    catch (error) { const asked = stop(child, { platform }); finish({ exit: null, unreaped: true, error: `${String(error.message ?? error)}; it is not proven stopped${asked.ok ? "" : ` (${asked.detail})`}` }); return; }
    const timer = setTimeout(() => {
      timedOut = true;
      const deadline = Date.now() + reapMs;
      const asked = stop(child, { platform });
      const unproven = (why) => finish({ exit: null, unreaped: true, error: `${late}; what it started is not proven stopped (${why})` });
      const look = () => {
        if (!asked.ok) { unproven(asked.detail); return; }
        const empty = gone(child, { platform });
        if (empty === true) { unproven("its process group is gone, but a process that left the group cannot be ruled out"); return; }
        if (empty === null && closed) { unproven("the program ended, and Windows gives no proof for the processes it started"); return; }
        if (Date.now() >= deadline) unproven(empty === null ? `the program had not ended ${Math.round(reapMs / 1000)} s after the stop` : `its process group still answered ${Math.round(reapMs / 1000)} s after the stop`);
      };
      poll = setInterval(look, pollMs); look();
    }, timeoutMs);
    child.stdout.on("data", (d) => { scanOut.push(d); out += d; if (out.length > 400000) out = out.slice(-200000); });
    child.stderr.on("data", (d) => { scanErr.push(d); out += d; if (out.length > 400000) out = out.slice(-200000); });
    child.on("error", (error) => { clearTimeout(timer); closed = true; if (!timedOut) finish({ exit: null, error: String(error.message ?? error) }); });
    child.on("close", (code, signal) => { clearTimeout(timer); closed = true; if (!timedOut) finish({ exit: code, signal }); });
  });
}

export function testProgramsAtOnce({ cpus = os.cpus().length } = {}) { return Math.max(1, cpus - 2); }

export function testWidth({ cpus = os.cpus().length, totalMemBytes = null, programs, jobs = testProgramsAtOnce({ cpus }), apps = 3, cap = 0.8, perWorkerBytes = 512 * 1024 * 1024 } = {}) {
  const cpuBudget = Math.max(1, Math.floor((cpus * cap) / apps));
  const ramBudget = Number.isFinite(totalMemBytes) && totalMemBytes > 0 ? Math.max(1, Math.floor((totalMemBytes * cap) / (apps * perWorkerBytes))) : Infinity;
  const budget = Math.min(cpuBudget, ramBudget);
  const atOnce = Math.max(1, Math.min(budget, jobs, Math.max(1, programs ?? budget)));
  return { budget, atOnce, threads: Math.max(1, Math.floor(budget / atOnce)) };
}

export async function runTests({ executables, crates, env = process.env, cpus = os.cpus().length, totalMemBytes = os.totalmem(), jobs = testProgramsAtOnce({ cpus }), timeoutMs = 30 * 60 * 1000, store = null, scope = null, spawn = nodeSpawn, hashOf = sha256File, platform = process.platform, stop = stopTree, gone = treeGone, record = recordLockChild, reapMs = 15000, pollMs = 100 }) {
  if (store && (typeof scope !== "string" || !scope)) throw new TypeError("runTests: a store needs a scope; a test pass cannot be remembered without the commit and gate it belongs to");
  const byCrate = {}; const counts = { programs: 0, ran: 0, cached: 0, unreaped: 0 };
  if (!Array.isArray(executables)) {
    for (const c of crates) byCrate[c.name] = { result: "unknown", detail: "the test build's receipt listed no test programs", programs: 0, passed: 0, failed: 0, ignored: 0 };
    return { byCrate, counts };
  }
  const owed = new Map(crates.map((c) => [c.name, c]));
  const work = [];
  for (const exe of executables) {
    const crate = owed.get(packageNameOf(exe.package_id));
    if (!crate) continue;
    work.push({ exe, crate, args: [] });
    if (crate.serialToo) work.push({ exe, crate, args: ["--test-threads=1"] });
  }
  counts.programs = work.length;
  const runs = new Map(crates.map((c) => [c.name, []]));
  const sideBySide = testWidth({ cpus, totalMemBytes, programs: work.filter((w) => !w.crate.quiet).length, jobs }); const alone = testWidth({ cpus, totalMemBytes, programs: 1, jobs: 1 });
  const one = async ({ exe, crate, args }) => {
    const threads = args.some((a) => a.startsWith("--test-threads")) ? null : (crate.quiet ? alone.threads : sideBySide.threads);
    const programEnv = { ...testProgramEnv(env, crate.assetGated === true), CARGO_MANIFEST_DIR: crate.dir, ...(threads === null ? {} : { RUST_TEST_THREADS: String(threads) }) };
    const key = `test-${crypto.createHash("sha256").update(JSON.stringify({ v: 2, scope, crate: crate.name, program: exe.sha256, args, env: testKeyEnv(programEnv) })).digest("hex")}`;
    if (counts.unreaped) { runs.get(crate.name).push({ ok: false, skipped: true, program: exe.target, detail: "not run: an earlier test program is not proven stopped" }); return; }
    const remembered = store?.get(key);
    if (remembered) { counts.cached += 1; runs.get(crate.name).push({ ...remembered.run, cached: true }); return; }
    let run;
    let actual = null;
    try { actual = hashOf(exe.path); } catch (error) { actual = null; run = { ok: false, program: exe.target, detail: `the listed program cannot be read (${error.message})` }; }
    if (!run && actual !== exe.sha256) run = { ok: false, program: exe.target, detail: "the program on disk is not the one the receipt lists (sha256 differs)" };
    if (!run) {
      counts.ran += 1;
      const r = await runOne({ file: exe.path, args, cwd: crate.dir, env: programEnv, timeoutMs, spawn, platform, stop, gone, record, reapMs, pollMs });
      if (r.unreaped) counts.unreaped += 1;
      const sum = libtestSummary(r.summary);
      const contradiction = r.exit === 0 ? libtestProblem(r.summary) : null;
      run = { ok: r.exit === 0 && !contradiction, program: exe.target, args, passed: sum?.passed ?? 0, failed: sum?.failed ?? 0, ignored: sum?.ignored ?? 0, detail: r.exit !== 0 ? (r.error ?? `exit ${r.exit}${r.signal ? ` (${r.signal})` : ""}: ${r.output.slice(-1500)}`) : contradiction ? `exited 0 but ${contradiction}` : "" };
      if (run.ok) store?.put(key, { run: { ok: true, program: run.program, args, passed: run.passed, failed: run.failed, ignored: run.ignored, detail: "" } });
    }
    runs.get(crate.name).push(run);
  };
  const loud = work.filter((w) => !w.crate.quiet); const quiet = work.filter((w) => w.crate.quiet);
  let next = 0;
  await Promise.all(Array.from({ length: Math.min(sideBySide.atOnce, loud.length) }, async () => { while (next < loud.length) { const w = loud[next]; next += 1; await one(w); } }));
  for (const w of quiet) await one(w);
  for (const c of crates) {
    const list = runs.get(c.name);
    const passed = list.reduce((n, r) => n + (r.passed ?? 0), 0); const failed = list.reduce((n, r) => n + (r.failed ?? 0), 0); const ignored = list.reduce((n, r) => n + (r.ignored ?? 0), 0);
    const bad = list.filter((r) => !r.ok);
    let result = "passed"; let detail = "";
    if (bad.length && bad.every((r) => r.skipped)) { result = "unknown"; detail = bad[0].detail; }
    else if (bad.length) { result = "failed"; detail = bad.map((r) => `${r.program}: ${r.detail}`).join(" | ").slice(0, 4000); }
    else if (ignored > 0 && !c.allowIgnored) { result = "failed"; detail = `${ignored} test(s) ignored and this crate is not named as allowed to ignore tests (${passed} passed; summed over ${list.length} program run(s))`; }
    byCrate[c.name] = { result, detail, programs: list.length, passed, failed, ignored };
  }
  return { byCrate, counts };
}
