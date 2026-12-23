// Linux producer. Measure Git itself across the real planner process tree.
// Pin contention to one allowed CPU and never use a timing ratio as proof.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const cli = fileURLToPath(new URL("../../../packages/release/cli/right-release.mjs", import.meta.url));

test("L28 L25 L196 a wider edit and CPU contention do not multiply Git requests", { skip: process.platform !== "linux" && "reads /proc and pins CPUs with taskset: Linux only" }, async t => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk git trace "));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const cwd = path.join(dir, "app");
  fs.mkdirSync(cwd);
  const env = { PATH: process.env.PATH, HOME: dir, TMPDIR: dir, GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: os.devNull };
  const git = (...args) => execFileSync("git", args, { cwd, env, encoding: "utf8" }).trim();
  git("init", "-q");
  const write = (name, body) => fs.writeFileSync(path.join(cwd, name), body);
  write("package.json", JSON.stringify({ name: "trace", version: "1.0.0", scripts: { test: "node --test" } }));
  const cpu = fs.readFileSync("/proc/self/status", "utf8").match(/^Cpus_allowed_list:\s*(\d+)/m)[1];
  const pin = ["-c", cpu, process.execPath];
  function plan(label) {
    const trace = path.join(dir, label + ".jsonl");
    const start = performance.now();
    const raw = execFileSync("taskset", [...pin, cli, "steps", "--host", "linux"], {
      cwd, env: { ...env, GIT_TRACE2_EVENT: trace }, timeout: 30000, encoding: "utf8",
    });
    const elapsedMs = performance.now() - start;
    const rows = fs.readFileSync(trace, "utf8").trim().split("\n").map(line => JSON.parse(line));
    const starts = rows.filter(e => e.event === "start");
    const exits = new Map(rows.filter(e => e.event === "exit").map(e => [e.sid, e]));
    assert.ok(starts.length && starts.length === exits.size, "missing Git process evidence");
    const commands = starts.map(({ sid }) => {
      const end = exits.get(sid);
      assert.ok(end && end.t_abs >= 0);
      return rows.find(e => e.sid === sid && e.event === "cmd_name").name;
    }).sort();
    assert.ok(commands.includes("ls-files"));
    const gitMs = [...exits.values()].reduce((ms, e) => ms + e.t_abs * 1000, 0);
    t.diagnostic(JSON.stringify({ label, commit: git("rev-parse", "HEAD"), count: commands.length, gitMs, elapsedMs }));
    return { commands, plan: JSON.parse(raw) };
  }
  function commit(count) {
    for (let n = 0; n < count; n++) write("unit-" + n + ".mjs", "export const value = " + count + ";\n");
    git("add", ".");
    git("-c", "user.name=Gate", "-c", "user.email=gate@example.invalid", "commit", "-qm", String(count));
  }
  commit(1);
  const small = plan("one");
  commit(128);
  const wide = plan("wide");
  assert.deepEqual(wide.commands, small.commands, "Git fan-out changed with the file count");
  assert.match(JSON.stringify(wide.plan), /unit-127\.mjs/);
  const warm = plan("repeat");
  assert.deepEqual(warm.plan, wide.plan);
  const load = spawn("taskset", [...pin, "-e",
    'const stop = Date.now() + 35000; process.stdout.write("ready"); while (Date.now() < stop) {}'],
    { cwd, env, stdio: ["ignore", "pipe", "inherit"] });
  try {
    await once(load.stdout, "data", { signal: AbortSignal.timeout(5000) });
    const ticks = () => Number(fs.readFileSync("/proc/" + load.pid + "/stat", "utf8").split(" ")[13]);
    const before = ticks();
    const busy = plan("contended");
    assert.ok(ticks() > before, "the competing process did no work during measurement");
    assert.deepEqual(busy.commands, warm.commands);
    assert.deepEqual(busy.plan, warm.plan);
    assert.equal(git("status", "--porcelain"), "");
  } finally {
    if (load.exitCode === null && load.kill()) await once(load, "exit");
  }
});
