// Exercise the release suite executable, its real subprocesses and the filesystem.
// These controls do not identify a historical Pulse writer or prove macOS TCC on Linux.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { runInMacAquaSession } from "../../../packages/release/macos-aqua-runner.mjs";
import { syncSnapshot, verifySnapshot } from "../../../packages/release/snapshot.mjs";
import { needsRealHost } from "../../../packages/release/test-support/real-host.mjs";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const release = path.join(root, "packages/release");
const input = path.join(root, "e2e-app/right-release.config.json");
const args = [path.join(release, "test-command.mjs"), "--config", "right-release.config.mjs"];
const capture = { encoding: "utf8", timeout: 15000 };
const digest = file => createHash("sha256").update(fs.readFileSync(file)).digest("hex");

function fixture(t) {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-host-")));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const checkout = path.join(dir, "app");
  fs.mkdirSync(checkout);
  const env = { PATH: process.env.PATH, HOME: dir, GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: process.platform === "win32" ? "NUL" : os.devNull };
  const git = (...args) => execFileSync("git", args, { cwd: checkout, env });
  git("init", "-q");
  fs.copyFileSync(input, path.join(checkout, "app.json"));
  const write = (name, body) => fs.writeFileSync(path.join(checkout, name), body);
  write("right-release.config.mjs", 'export default {tests:{suites:[{name:"read-app",node:"read.mjs"}]}};\n');
  write("writer.mjs", `
    import fs from "node:fs";
    const file = fs.realpathSync(process.argv[2]);
    fs.appendFileSync(file, "writer=" + process.pid);
    console.log(JSON.stringify({event:"write", pid:process.pid, ppid:process.ppid, file}));
  `);
  write("read.mjs", `
    import fs from "node:fs";
    import path from "node:path";
    import { spawnSync } from "node:child_process";
    import { createHash } from "node:crypto";
    const file = path.resolve(process.env.INPUT || "app.json");
    const child = process.env.WRITE_TO && spawnSync(process.execPath, ["writer.mjs", process.env.WRITE_TO], {stdio:"inherit"});
    console.log(JSON.stringify({event:"read", pid:process.pid, ppid:process.ppid, uid:process.getuid?.(), file, writer:child?.pid}));
    if (child && child.status !== 0) throw new Error("writer failed");
    const bytes = fs.readFileSync(file);
    const {app} = JSON.parse(bytes);
    console.log(JSON.stringify({event:"loaded", app, hash:createHash("sha256").update(bytes).digest("hex")}));
  `);
  git("add", ".");
  git("-c", "user.name=Acceptance", "-c", "user.email=gate@example.invalid", "commit", "-qm", "test input");
  return { dir, checkout, env };
}

function checkSuite(result, file, failure, context) {
  const log = context + "\n" + result.stdout + result.stderr;
  assert.ifError(result.error);
  assert.equal(result.signal, null, log);
  assert.equal(result.status, failure ? 1 : 0, log);
  const events = result.stdout.trim().split(/\r?\n/).map(line => JSON.parse(line));
  const read = events.find(e => e.event === "read");
  const writes = events.filter(e => e.event === "write");
  assert.equal(events[0].event, "test_suite_started", log);
  assert.equal(events.at(-1).event, "test_suite_completed", log);
  assert.equal(events.at(-1).suite, "read-app", log);
  assert.equal(events.at(-1).exitCode, result.status, log);
  assert.equal(read?.file, file, log);
  assert.equal(read.uid, process.getuid?.(), log);
  if (failure) {
    assert.match(result.stderr, failure, log);
    assert.ok(!events.some(e => e.event === "loaded"), log);
  } else {
    assert.deepEqual(events.find(e => e.event === "loaded"), { event: "loaded", app: "rke2e", hash: digest(input) }, log);
  }
  return { read, writes };
}

test("L55 only a helper write inside the selected snapshot breaks the release suite", t => {
  const { dir, checkout, env } = fixture(t);
  const spec = { checkout, root: path.join(dir, "snapshots"), managedRoot: null };
  const snapshot = syncSnapshot(spec);
  const source = fs.readFileSync(input, "utf8");
  const file = path.join(snapshot.path, "app.json");
  const outside = path.join(dir, "unrelated.json");
  fs.copyFileSync(input, outside);
  function run(target) {
    const result = spawnSync(process.execPath, args, { ...capture, cwd: snapshot.path,
      env: target ? { ...env, WRITE_TO: target } : env });
    const { read, writes } = checkSuite(result, file, target === file ? /SyntaxError/ : null, "snapshot suite");
    assert.equal(read.ppid, result.pid);
    if (target) {
      assert.ok(read.writer > 0);
      assert.deepEqual(writes, [{ event: "write", pid: read.writer, ppid: read.pid, file: target }]);
      assert.equal(fs.readFileSync(target, "utf8"), source + "writer=" + read.writer);
    } else {
      assert.equal(read.writer, undefined);
      assert.deepEqual(writes, []);
    }
    t.diagnostic(JSON.stringify({ commit: snapshot.commit, read, writes, status: result.status }));
  }
  run();
  run(outside);
  assert.equal(verifySnapshot(spec).tree, snapshot.tree);
  run(file);
  assert.throws(() => verifySnapshot(spec), { code: "mismatch" });
  assert.equal(fs.readFileSync(path.join(checkout, "app.json"), "utf8"), source);
  const restored = syncSnapshot(spec);
  assert.equal(restored.commit, snapshot.commit);
  assert.equal(restored.path, snapshot.path);
  run();
  assert.equal(verifySnapshot(spec).tree, snapshot.tree);
});

// Only Darwin goes through launchd. Other POSIX hosts run the actual --exec
// worker and inspect the child's exit record, not the worker's own exit code.
function runner(dir, cwd, env) {
  const spec = { command: process.execPath, args, cwd, env };
  if (process.platform === "darwin") return runInMacAquaSession({ ...spec, timeoutMs: 30000 });
  const request = path.join(dir, "request.json");
  const exitFile = path.join(dir, "exit.json");
  fs.rmSync(exitFile, { force: true });
  fs.writeFileSync(request, JSON.stringify({ ...spec, exitFile }));
  const worker = spawnSync(process.execPath, [path.join(release, "macos-aqua-runner.mjs"), "--exec", request],
    { ...capture, cwd, env });
  assert.ifError(worker.error);
  assert.equal(worker.status, 0, worker.stderr);
  return { stdout: worker.stdout, stderr: worker.stderr, ...JSON.parse(fs.readFileSync(exitFile, "utf8")) };
}

test("L80 host and runner distinguish readable, denied and missing required app input", { skip: process.platform === "darwin" && needsRealHost("bootstraps a launchd job with launchctl") }, t => {
  const { dir, checkout, env } = fixture(t);
  const file = path.join(checkout, "app.json");
  function compare(target, failure) {
    const context = process.platform === "darwin" ? "launchd Aqua" : process.platform + " --exec worker";
    const session = { ...env, INPUT: target };
    const direct = spawnSync(process.execPath, args, { ...capture, cwd: checkout, env: session });
    const hosted = runner(dir, checkout, session);
    for (const [name, result] of [["host", direct], [context, hosted]]) {
      const { read } = checkSuite(result, target, failure, name);
      if (failure) assert.ok(result.stderr.includes(target), name + " did not identify the failed path");
      t.diagnostic(JSON.stringify({ context: name, read, status: result.status, error: result.stderr.match(/\b(EACCES|EPERM|ENOENT)\b/)?.[0] }));
    }
  }
  compare(input); // Also exercise the checkout's actual volume under both identities.
  compare(file);
  // chmod cannot deny reading on Windows; an access rule can, and Node names that error differently.
  if (process.platform === "win32") execFileSync(path.join(process.env.SystemRoot, "System32", "icacls.exe"), [file, "/deny", "*S-1-1-0:(RD)"]);
  else fs.chmodSync(file, 0);
  compare(file, process.platform === "win32" ? /EPERM: operation not permitted, open/ : /EACCES: permission denied, open/);
  fs.unlinkSync(file);
  compare(file, /ENOENT: no such file or directory, open/);
  fs.copyFileSync(input, file);
  compare(file);
});
