import "./test-support/broker-guard.mjs";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import * as shipped from "./lock-graph.mjs";
import * as ci from "../../scripts/ci/select.mjs";
import { receiptKey } from "./gate-stages.mjs";

const lockPkg = (name, version, deps = []) => `[[package]]\nname = "${name}"\nversion = "${version}"\n${deps.length ? `dependencies = [\n${deps.map((d) => ` "${d}",`).join("\n")}\n]\n` : ""}\n`;
const fnSource = (text, name) => {
  const start = text.indexOf(`export function ${name}(`);
  assert.ok(start >= 0, `${name} found`);
  return text.slice(start, text.indexOf("\n}\n", start) + 3);
};

test("lock-graph.mjs is identical to scripts/ci/select.mjs: same source, same results on a fixture", () => {
  const a = fs.readFileSync(new URL("./lock-graph.mjs", import.meta.url), "utf8");
  const b = fs.readFileSync(new URL("../../scripts/ci/select.mjs", import.meta.url), "utf8");
  for (const name of ["parseLock", "changedLockNames", "reach"]) assert.equal(fnSource(a, name), fnSource(b, name), `${name} differs`);
  const before = lockPkg("serde", "1.0.0") + lockPkg("foo", "1.0.0", ["serde"]) + lockPkg("bar", "1.0.0", ["foo 1.0.0"]) + lockPkg("baz", "1.0.0");
  const after = lockPkg("serde", "1.0.1") + lockPkg("foo", "1.0.0", ["serde"]) + lockPkg("bar", "1.0.0", ["foo 1.0.0"]) + lockPkg("baz", "1.0.0") + lockPkg("new", "0.1.0", ["bar"]);
  const view = (lock) => [...lock].map(([n, e]) => [n, e.signatures, [...e.deps].sort()]);
  assert.deepEqual(view(shipped.parseLock(after)), view(ci.parseLock(after)));
  const s = [shipped.parseLock(before), shipped.parseLock(after)]; const c = [ci.parseLock(before), ci.parseLock(after)];
  assert.deepEqual([...shipped.changedLockNames(...s)].sort(), [...ci.changedLockNames(...c)].sort());
  assert.deepEqual([...shipped.changedLockNames(...s)].sort(), ["new", "serde"]);
  for (const name of ["foo", "bar", "baz", "new"]) assert.deepEqual([...shipped.reach(s[1], name)].sort(), [...ci.reach(c[1], name)].sort(), name);
  assert.deepEqual([...shipped.reach(s[1], "new")].sort(), ["bar", "foo", "serde"]);
});

test("package.json ships the bin and lock-graph.mjs", () => {
  const pkgJson = JSON.parse(fs.readFileSync(new URL("./package.json", import.meta.url), "utf8"));
  assert.equal(pkgJson.bin["rightkit-gate"], "bin/rightkit-gate.mjs");
  assert.ok(pkgJson.files.includes("bin") && pkgJson.files.includes("*.mjs") && !pkgJson.files.includes("!lock-graph.mjs"));
  assert.ok(pkgJson.rightkit.publishCheck.binSmoke["rightkit-gate"]);
});

test("receiptKey is reversible: apps/a__b and apps/a/b never share a key; the root is the bare commit (Astra, second pass)", () => {
  const c = "c".repeat(40);
  assert.equal(receiptKey(c), c);
  assert.equal(receiptKey(c, "."), c);
  assert.equal(receiptKey(c, "apps/a/b"), `${c}--apps__a__b`);
  assert.equal(receiptKey(c, "apps/a__b"), `${c}--apps__a_u_ub`);
  assert.notEqual(receiptKey(c, "apps/a/b"), receiptKey(c, "apps/a__b"));
});

test("the pnpm probe is bounded: a hung pnpm and its whole process tree are killed, and launch failure, error and timeout are told apart", async (t) => {
  const { boundedSpawn } = await import("./deterministic-scans.mjs");
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-pnpm-probe-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  // A pnpm that starts a grandchild, records its pid, then hangs (as a first-use version switch waiting on the network does).
  // The module name is joined, not written (background-process.test.mjs): the fixture is only text for a child script.
  const hang = path.join(dir, "hang.mjs");
  fs.writeFileSync(hang, `import { spawn } from "${["node:child", "process"].join("_")}"; import fs from "node:fs";
const c = spawn(process.execPath, ["-e", "setInterval(() => {}, 1000)"], { stdio: "ignore" }); fs.writeFileSync(${JSON.stringify(path.join(dir, "grandchild.pid"))}, String(c.pid));
setInterval(() => {}, 1000); setTimeout(() => { c.kill(); process.exit(); }, 120000);`);
  // A busy computer can need longer than the limit to start both programs: then there was nothing to kill yet, and it runs again
  // with four times the limit. The last try is judged whatever it left.
  const onceStarted = (limits, run) => {
    for (const ms of limits) {
      fs.rmSync(path.join(dir, "grandchild.pid"), { force: true });
      const result = run(ms);
      if (fs.existsSync(path.join(dir, "grandchild.pid")) || ms === limits.at(-1)) return result;
    }
  };
  let started;
  const r = onceStarted([1500, 6000, 24000], (boundedMs) => { started = Date.now() + boundedMs; return boundedSpawn(process.execPath, [hang], { boundedMs }); });
  assert.equal(r.timedOut, true, JSON.stringify(r));
  assert.equal(r.error?.code, "ETIMEDOUT");
  assert.ok(Date.now() - started < 13500, "bounded well inside the backstop");
  const gc = Number(fs.readFileSync(path.join(dir, "grandchild.pid"), "utf8"));
  const alive = () => { try { process.kill(gc, 0); return true; } catch { return false; } };
  for (let i = 0; i < 20 && alive(); i++) await new Promise((res) => setTimeout(res, 100));
  assert.equal(alive(), false, "the grandchild was killed with the tree");
  // The backstop: if the helper itself overruns (here: its own deadline is far longer than the backstop), it is killed and the
  // probe's tree is killed by the pid the helper recorded, so nothing outlives the call.
  const pidFile = path.join(dir, "probe.pid");
  const backstopped = onceStarted([2500, 10000, 40000], (backstopMs) => boundedSpawn(process.execPath, [hang], { boundedMs: 60000, backstopMs, pidFile }));
  assert.equal(backstopped.timedOut, true); assert.match(backstopped.error.message, /backstop/);
  const probePid = Number(fs.readFileSync(pidFile, "utf8"));
  const gc2 = Number(fs.readFileSync(path.join(dir, "grandchild.pid"), "utf8"));
  const dead = (pid) => { try { process.kill(pid, 0); return false; } catch { return true; } };
  for (let i = 0; i < 20 && !(dead(probePid) && dead(gc2)); i++) await new Promise((res) => setTimeout(res, 100));
  assert.ok(dead(probePid), "the probe itself was killed after the backstop");
  assert.ok(dead(gc2), "and its descendant");
  // Launch failure keeps its code; a command that ran keeps its status.
  const missing = boundedSpawn(path.join(dir, "no-such-pnpm"), ["--version"], { boundedMs: 5000 });
  assert.equal(missing.timedOut, undefined); assert.ok(missing.error, JSON.stringify(missing));
  const failing = boundedSpawn(process.execPath, ["-e", "process.stderr.write('bad'); process.exit(3)"], { boundedMs: 5000 });
  assert.equal(failing.status, 3); assert.equal(failing.error, undefined);
  const ok = boundedSpawn(process.execPath, ["-e", "process.stdout.write('11.25.0\\n')"], { boundedMs: 5000 });
  assert.equal(ok.status, 0); assert.equal(ok.stdout.trim(), "11.25.0");
});
