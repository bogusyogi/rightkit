// C05: two real packaged consumers share one initially empty Rustup root.
// Only an installer whose live ancestry leads to our child is interrupted.
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";

// Rustup 1.28 names each component it fetches and installs; Rustup 1.29 says only how many it is downloading.
// The channel sync alone is not progress: nothing is fetched yet.
export const RUSTUP_PROGRESS = /(downloading|installing) (component\b|\d+ components?\b)/;

const sha256 = (file) => createHash("sha256").update(fs.readFileSync(file)).digest("hex");
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const normalize = (file) => {
  const resolved = fs.realpathSync(file);
  return process.platform === "win32" ? resolved.toLowerCase() : resolved;
};
const same = (a, b) => normalize(a) === normalize(b);
const writeJSON = (file, value) => fs.writeFileSync(file, JSON.stringify(value, null, 2) + "\n");

function environment(source, changes) {
  const remove = new Set([...Object.keys(changes), "NODE_OPTIONS", "NODE_PATH", "GH_TOKEN", "GITHUB_TOKEN", "RUSTUP_TOOLCHAIN"].map((name) => name.toUpperCase()));
  return { ...Object.fromEntries(Object.entries(source).filter(([name]) => !remove.has(name.toUpperCase()))), ...changes };
}

function ledger(file) {
  if (!fs.existsSync(file)) return [];
  const raw = fs.readFileSync(file, "utf8");
  // Ignore only an append still in flight. Final reads require complete JSON.
  return raw.slice(0, raw.lastIndexOf("\n") + 1).split("\n").filter(Boolean).map((line) => JSON.parse(line));
}

function processTable() {
  if (process.platform === "win32") {
    const raw = execFileSync("powershell.exe", ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command",
      "@(Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,CreationDate) | ConvertTo-Json -Compress"],
    { encoding: "utf8", windowsHide: true, timeout: 15_000, maxBuffer: 4 * 1024 * 1024 });
    return new Map(JSON.parse(raw).map((row) => [Number(row.ProcessId), { pid: Number(row.ProcessId), parent: Number(row.ParentProcessId), start: String(row.CreationDate) }]));
  }
  const raw = execFileSync("ps", ["-A", "-o", "pid=,ppid=,lstart="], { encoding: "utf8", timeout: 10_000, maxBuffer: 4 * 1024 * 1024 });
  return new Map(raw.trim().split("\n").filter(Boolean).map((line) => {
    const [, pid, parent, start] = /^\s*(\d+)\s+(\d+)\s+(.+?)\s*$/.exec(line) ?? [];
    assert.ok(pid, "could not read a process identity");
    return [Number(pid), { pid: Number(pid), parent: Number(parent), start }];
  }));
}

function descendsFrom(table, pid, root) {
  const seen = new Set();
  while (pid > 1 && !seen.has(pid)) {
    if (pid === root) return true;
    seen.add(pid); pid = table.get(pid)?.parent ?? 0;
  }
  return false;
}

// Recheck the recorded observer -> gate -> packaged Node child ancestry.
// POSIX also rechecks each start identity before signaling a descendant.
function stopOwnedTree(rootPID, owner, expected = null) {
  assert.equal(owner.exited, false, "refusing to signal after the owned consumer exited");
  const table = processTable(), root = table.get(rootPID);
  assert.ok(root && descendsFrom(table, rootPID, owner.child.pid), "refusing to signal a process outside the owned consumer");
  if (expected) {
    assert.equal(root.parent, expected.pid, "Rustup delegate no longer belongs to its recorded observer");
    assert.equal(table.get(expected.pid)?.parent, expected.parent_pid, "observer no longer belongs to its recorded gate");
    assert.equal(table.get(expected.parent_pid)?.parent, owner.child.pid, "gate no longer belongs to this packaged consumer");
  }
  if (process.platform === "win32") {
    const result = spawnSync("taskkill.exe", ["/PID", String(rootPID), "/T", "/F"], { encoding: "utf8", windowsHide: true, timeout: 15_000 });
    assert.equal(result.status, 0, `owned tree termination failed: ${result.stderr || result.stdout}`);
  } else {
    const members = [...table.values()].filter((row) => descendsFrom(table, row.pid, rootPID));
    const depth = (row) => { let count = 0, pid = row.pid; while (pid !== rootPID && table.has(pid)) { count++; pid = table.get(pid).parent; } return count; };
    members.sort((a, b) => depth(b) - depth(a));
    for (const row of members) {
      const current = processTable().get(row.pid);
      if (!current) continue;
      assert.equal(current.start, row.start, "a numeric process id was reused; no signal sent");
      assert.equal(current.parent, row.parent, "a process changed ownership; no signal sent");
      try { process.kill(row.pid, "SIGKILL"); } catch (error) { if (error.code !== "ESRCH") throw error; }
    }
  }
  return { pid: rootPID, parent_pid: root.parent, started: root.start };
}

function startConsumer({ entry, repo, revision, env, dir, label }) {
  const stdout = path.join(dir, `${label}.stdout.json`), stderr = path.join(dir, `${label}.stderr.log`);
  const out = fs.openSync(stdout, "wx"), err = fs.openSync(stderr, "wx");
  const argv = [entry, "--to", "compile", "--repo", repo, "--commit", revision, "--json"];
  const child = spawn(process.execPath, argv, { cwd: repo, env, stdio: ["ignore", out, err], windowsHide: true });
  fs.closeSync(out); fs.closeSync(err);
  const state = { child, exited: false, started: Date.now(), stdout, stderr, label };
  state.done = new Promise((resolve, reject) => {
    child.once("error", (error) => { state.exited = true; reject(error); });
    child.once("exit", (code, signal) => { state.exited = true; state.code = code; state.signal = signal; state.ended = Date.now(); resolve(state); });
  });
  state.done.catch(() => {}); // propagate below, without an early unhandled rejection
  return state;
}

function logsUnder(root) {
  if (!fs.existsSync(root)) return [];
  return fs.readdirSync(root, { withFileTypes: true }).flatMap((entry) => {
    const file = path.join(root, entry.name);
    return entry.isDirectory() ? logsUnder(file) : entry.isFile() && entry.name.endsWith(".log") ? [file] : [];
  });
}

// The Rustup proxies this journey witnesses: the first folder on PATH whose rustc is the rustup program itself (Rustup
// installs its proxies as links to, or copies of, itself). The first rustup on PATH need not be that folder: on macOS
// (r22 run 49444125856) the rustc beside it was another program. Every folder seen is kept as evidence and named
// when none qualifies.
export function rustupProxies(env, { platform = process.platform, hash = sha256 } = {}) {
  const key = Object.keys(env).find((name) => name.toUpperCase() === "PATH");
  const ext = platform === "win32" ? ".exe" : "";
  const isFile = (file) => { try { return fs.statSync(file).isFile(); } catch { return false; } };
  const seen = [];
  for (const raw of String(env[key] ?? "").split(path.delimiter)) {
    const dir = raw.replace(/^"|"$/g, "");
    if (!dir) continue;
    const rustup = path.resolve(dir, "rustup" + ext), rustc = path.resolve(dir, "rustc" + ext);
    if (!isFile(rustup)) continue;
    const row = { dir: path.resolve(dir), rustup_sha256: hash(rustup), rustc_sha256: isFile(rustc) ? hash(rustc) : null };
    seen.push(row);
    if (row.rustc_sha256 === row.rustup_sha256) return { dir: row.dir, rustup, rustc, seen };
  }
  throw new Error(`the native toolchain witness needs Rustup's proxies on PATH: no folder holds a rustc that is rustup itself (${JSON.stringify(seen)})`);
}

export async function toolchainJourney({ pkg, env, run, repo, write, commit, engine, probe }) {
  assert.ok(path.isAbsolute(probe) && fs.statSync(probe).isFile(), "real qualified probe is required");
  const started = Date.now(), deadline = started + 8 * 60_000;
  const dir = fs.mkdtempSync(path.join(env.RUNNER_TEMP, "native-toolchain-"));
  const evidence = path.join(env.RUNNER_TEMP, "gate-proof", "toolchain");
  fs.mkdirSync(evidence, { recursive: true });
  const root = path.join(dir, "rustup"), observers = path.join(dir, "observers");
  fs.mkdirSync(root); fs.mkdirSync(observers);
  assert.deepEqual(fs.readdirSync(root), [], "installer witness must begin with an empty Rustup root");
  const proxies = rustupProxies(env);
  writeJSON(path.join(evidence, "rustup-proxies.json"), proxies.seen);
  const rustup = proxies.rustup, realRustc = proxies.rustc;
  assert.equal(sha256(realRustc), sha256(rustup), "rustc must be the real Rustup proxy, not a replacement compiler");
  const observed = path.join(observers, path.basename(realRustc)), events = path.join(evidence, "rustup.jsonl");
  fs.copyFileSync(probe, observed, fs.constants.COPYFILE_EXCL); fs.chmodSync(observed, 0o755);
  writeJSON(observed + ".json", { Program: realRustc, Ledger: events, ObserveRustup: true });
  const originalPath = env[Object.keys(env).find((key) => key.toUpperCase() === "PATH")];
  const floor = path.join(env.GATE_HOME, "floor.json"), floorHash = sha256(floor);
  const homeA = path.join(dir, "home-a"), homeB = path.join(dir, "home-b");
  for (const home of [homeA, homeB]) { fs.mkdirSync(home); fs.copyFileSync(floor, path.join(home, "floor.json")); }
  const configured = (home) => environment(env, { GATE_HOME: home, RUSTUP_HOME: root, PATH: [observers, proxies.dir, originalPath].join(path.delimiter) });
  const envA = configured(homeA), envB = configured(homeB);
  const paths = (environment) => JSON.parse(execFileSync(env.RK_GATE, ["paths", "--json"], { env: environment, encoding: "utf8", windowsHide: true, timeout: 30_000 }));
  const pathsA = paths(envA), pathsB = paths(envB);
  assert.ok(same(pathsA.rustup_home, root)); assert.ok(same(pathsB.rustup_home, root));
  assert.equal(pathsA.rustup_install_lock, pathsB.rustup_install_lock);
  assert.equal(pathsA.toolchain_requests_dir, pathsB.toolchain_requests_dir);
  assert.notEqual(pathsA.home, pathsB.home);
  write("rust-toolchain.toml", '[toolchain]\nchannel = "1.100.1"\nprofile = "minimal"\ncomponents = ["rustfmt", "clippy"]\n');
  // This phase requests context preparation and a version check, without
  // repeating the actual app producers already executed by B02.
  write("gate.json", JSON.stringify({ checks: [{ id: "standard", standard: true },
    { id: "pinned-rustc-version", kind: "cargo", dir: ".", cmd: "rustc --version", reads: ["rust-toolchain.toml"] }], workspaces: [] }, null, 2) + "\n");
  const revision = commit("Observe real shared toolchain installation without repeating app producers");
  const entry = path.join(pkg, JSON.parse(fs.readFileSync(path.join(pkg, "package.json"))).bin["rightkit-gate"]);
  const allowedStarts = () => ledger(events).filter((row) => row.kind === "rustup-start" && row.auto_install_set === false);
  const disabled = run(["--to", "preflight"], 1, /pinned-rustc-version/, repo, revision, envA);
  assert.equal(allowedStarts().length, 0, "preflight started a toolchain installer");
  assert.equal((disabled.jobs ?? []).length, 0); assert.equal((disabled.go_qa ?? []).length, 0);
  const named = disabled.class_a.checks.find((row) => row.id === "pinned-rustc-version");
  assert.equal(named.status, "fail");
  assert.match(fs.readFileSync(named.log, "utf8"), /not installed|not available|no installed toolchain/i);
  assert.ok(ledger(events).some((row) => row.kind === "rustup-start" && row.auto_install_set && row.auto_install === "0"));
  assert.equal(fs.existsSync(path.join(root, "toolchains")) && fs.readdirSync(path.join(root, "toolchains")).length > 0, false);
  const consumers = [];
  const until = async (predicate, message, cap = deadline) => {
    while (Date.now() < Math.min(deadline, cap)) {
      const value = predicate(); if (value) return value;
      await pause(25);
    }
    throw new Error(message);
  };
  let first, second, interrupt, maximumActive = 0;
  try {
    first = startConsumer({ entry, repo, revision, env: envA, dir: evidence, label: "first" }); consumers.push(first);
    const initial = await until(() => {
      assert.equal(first.exited, false, "first consumer ended before an actual installer start");
      return allowedStarts()[0];
    }, "real Rustup installer did not start", started + 90_000);
    assert.ok(same(initial.rustup_home, root)); assert.equal(initial.program, realRustc);
    second = startConsumer({ entry, repo, revision, env: envB, dir: evidence, label: "successor" }); consumers.push(second);
    const progress = await until(() => {
      assert.equal(first.exited, false, "first installer completed before its interruption witness");
      assert.equal(second.exited, false, "successor stopped while the first installer was active");
      assert.equal(allowedStarts().length, 1, "different gate homes started overlapping Rustup installers");
      const rows = ledger(events);
      assert.equal(rows.some((row) => row.kind === "rustup-exit" && row.pid === initial.pid), false, "first installer ended before actual progress could be interrupted");
      const actual = rows.find((row) => row.kind === "rustup-progress" && row.pid === initial.pid && RUSTUP_PROGRESS.test(row.message));
      const admitted = logsUnder(path.join(homeB, "logs", "checks")).some((file) => /app standard: met/.test(fs.readFileSync(file, "utf8")));
      return actual && admitted && Date.now() - second.started >= 500 ? actual : null;
    }, "overlapping consumers did not reach real Rustup progress and standard admission", started + 120_000);
    const identity = stopOwnedTree(initial.child_pid, first, initial);
    interrupt = { after_progress: progress.message, delegate: identity, at_ms: Date.now(), method: "owned-delegate-tree" };
    const exit = await until(() => ledger(events).find((row) => row.kind === "rustup-exit" && row.pid === initial.pid), "interrupted real installer did not report its exit", Date.now() + 20_000);
    assert.notEqual(exit.code, 0, "the interrupted installer unexpectedly succeeded");
    await until(() => first.exited, "first packaged consumer did not release its installation lock", Date.now() + 30_000);
    await first.done; assert.notEqual(first.code, 0);
    await until(() => second.exited, "successor installation exceeded the native witness budget");
    await second.done; assert.equal(second.code, 0, fs.readFileSync(second.stderr, "utf8"));
    const passed = JSON.parse(fs.readFileSync(second.stdout, "utf8"));
    assert.equal(passed.door.exit_code, 0); assert.equal(passed.door.engine_commit, engine);
    assert.equal(passed.commit, revision); assert.equal(passed.class_a.status, "pass");
    assert.equal((passed.jobs ?? []).length, 0); assert.equal((passed.go_qa ?? []).length, 0);
    const installs = allowedStarts(); assert.equal(installs.length, 2, "expected one interrupted attempt and one recovery installer");
    const active = new Set();
    for (const row of ledger(events)) {
      if (row.auto_install_set !== false) continue;
      if (row.kind === "rustup-start") { active.add(row.pid); maximumActive = Math.max(maximumActive, active.size); }
      if (row.kind === "rustup-exit") active.delete(row.pid);
    }
    assert.equal(maximumActive, 1, "real installers overlapped"); assert.equal(active.size, 0);
    const completed = ledger(events).filter((row) => row.kind === "rustup-exit" && row.auto_install_set === false && row.code === 0);
    assert.equal(completed.length, 1);
    assert.ok(fs.readdirSync(path.join(root, "toolchains")).some((name) => name.startsWith("1.100.1-")), "success did not install the pinned compiler");
    const installedMarkers = fs.readdirSync(pathsA.toolchain_requests_dir, { withFileTypes: true }).filter((row) => row.isDirectory()).flatMap((row) => {
      const file = path.join(pathsA.toolchain_requests_dir, row.name, ".installed");
      if (!fs.existsSync(file)) return [];
      const marker = JSON.parse(fs.readFileSync(file, "utf8"));
      return marker.rustup_home && fs.existsSync(marker.rustup_home) && same(marker.rustup_home, root) ? [{ file, sha256: sha256(file), pin: marker.pin }] : [];
    });
    assert.equal(installedMarkers.length, 1); assert.match(installedMarkers[0].pin, /^[0-9a-f]{64}$/);
    const reused = run(["--to", "compile"], 0, /--to compile: pass/, repo, revision, envA);
    assert.equal((reused.jobs ?? []).length, 0); assert.equal((reused.go_qa ?? []).length, 0);
    assert.equal(allowedStarts().length, 2, "a second gate home repeated installation after recovery");
    for (const home of [homeA, homeB]) assert.equal(sha256(path.join(home, "floor.json")), floorHash);
    assert.equal(sha256(observed), sha256(probe)); assert.equal(sha256(realRustc), sha256(rustup));
    const report = { schema: "rightkit.gate-toolchain-journey/1", commit: revision, engine,
      pin: "1.100.1", profile: "minimal", components: ["rustfmt", "clippy"], initially_empty: true, rustup_home: pathsA.rustup_home,
      homes: [pathsA.home, pathsB.home], shared_install_lock: pathsA.rustup_install_lock, shared_requests_dir: pathsA.toolchain_requests_dir,
      proxy_sha256: sha256(realRustc), probe_sha256: sha256(probe), floor_sha256: floorHash,
      preflight: { status: "refused", check: "pinned-rustc-version", installers: 0, local_jobs: 0, go_qa: 0 },
      interruption: interrupt, recovery: "pass", cross_home_reuse: "pass", max_active_installers: maximumActive,
      installer_attempts: 2, completed_installations: 1, local_jobs: 0, go_qa: 0,
      installed_marker: installedMarkers[0], ledger_sha256: sha256(events), seconds: (Date.now() - started) / 1000 };
    writeJSON(path.join(evidence, "report.json"), report);
    return report;
  } finally {
    // Failure retains logs and terminates only the children started here.
    for (const consumer of consumers) if (!consumer.exited) {
      try { stopOwnedTree(consumer.child.pid, consumer); } catch (error) { console.error("owned toolchain consumer cleanup:", error.message); }
      await Promise.race([consumer.done.catch(() => {}), pause(10_000)]);
    }
  }
}
