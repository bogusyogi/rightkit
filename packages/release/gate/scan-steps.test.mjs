import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { CLASS_A_RULES, generateSteps, plan, scanCommand } from "./scan-steps.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const quiet = { out: () => {}, err: () => {} };

test("T57: every Class A rule the planner emits for this repository is in scan --list, on every host", () => {
  for (const platform of ["linux", "darwin", "win32"]) {
    const rules = new Set(plan(ROOT, { platform, includeTests: true }).scans.filter((s) => s.class === "A").map((s) => s.id.split(":")[0]));
    const missing = [...rules].filter((r) => !CLASS_A_RULES.includes(r));
    assert.deepEqual(missing, [], `${platform}: planner rules missing from CLASS_A_RULES`);
  }
});

test("T57: the step list carries every planned row: each Class A row is a check or inside one, each Class B row a b or tests step", () => {
  for (const host of ["linux", "darwin", "win32"]) {
    const planned = plan(ROOT, { platform: host, includeTests: true });
    const { list, notes } = generateSteps(ROOT, { host });
    const checkIds = new Set(list.checks.map((c) => c.id));
    assert.ok(checkIds.has("app-rules"), `${host}: the app check is a check`);
    for (const s of planned.scans.filter((x) => x.class === "A")) {
      if (s.deferred) { assert.ok(notes.some((n) => n.startsWith(`${s.id}:`)), `${host}: deferred ${s.id} is named in the notes`); continue; }
      assert.ok(checkIds.has(s.id) || checkIds.has(s.id.split(":")[0]), `${host}: ${s.id} has a check`);
    }
    const apps = [...new Set([
      ...notes.filter((n) => n.includes("a nested app;")).map((n) => n.replace(/^workspace (\S+):.*$/, "$1")),
      ...notes.filter((n) => n.includes(": runs in the nested app ")).map((n) => n.replace(/^.*: runs in the nested app (\S+);.*$/, "$1")),
    ])];
    const dirOf = (x) => { const at = x.args.indexOf("--dir"); return at >= 0 ? String(x.args[at + 1]) : String(x.cwd ?? "."); };
    const inApp = (x) => apps.some((d) => dirOf(x) === d || dirOf(x).startsWith(`${d}/`));
    for (const w of list.workspaces) for (const step of [...w.b, ...w.tests]) for (const d of apps) assert.ok(!step.includes(`--dir ${d} `), `${host}: ${step} runs in the nested app ${d}`);
    const stepCount = list.workspaces.reduce((n, w) => n + w.b.length + w.tests.length, 0);
    for (const w of list.workspaces) for (const step of w.b) assert.ok((step.match(/ --no-run\b/g) ?? []).length <= 1, `${host}: ${step}`);
    const rustTests = planned.scans.filter((x) => x.class === "B" && !inApp(x) && x.tool === "cargo" && x.args[0] === "test" && !x.args.includes("--no-run")).length;
    assert.equal(stepCount, planned.scans.filter((x) => x.class === "B" && !inApp(x)).length + rustTests, `${host}: one step per Class B row outside a nested app, and a Rust test row twice (built, then run)`);
  }
});

test("a Rust test is built in b with --no-run and run in tests with the same words, and every cargo step is release", () => {
  const { list } = generateSteps(ROOT, { host: "linux" });
  for (const w of list.workspaces) {
    for (const t of w.tests.filter((c) => /(^| )cargo test /.test(c))) {
      const built = t.replace(" --no-fail-fast", "").replace(/ -- .*$/, "").concat(" --no-run");
      assert.ok(w.b.some((b) => b === built || b.startsWith(`${built} `) || b.replace(/ --no-run$/, "") === t.replace(" --no-fail-fast", "").replace(/ -- .*$/, "")), `built in b: ${t}`);
    }
    for (const step of [...w.b, ...w.tests].filter((c) => / cargo (build|check|clippy|test|doc) /.test(` ${c} `.replace(/^ [A-Z_]+=\S+/, " ")))) {
      assert.match(step, /--profile release|--release/, step);
    }
  }
});

test("scan: an unknown rule cannot run (2), a broken file is a finding (1), a good one passes (0)", async () => {
  assert.equal(await scanCommand(["no-such-rule"], quiet), 2);
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-scan-"));
  try {
    fs.writeFileSync(path.join(dir, "good.json"), "{\"a\": 1}\n");
    fs.writeFileSync(path.join(dir, "bad.json"), "{\"a\": \n");
    assert.equal(await scanCommand(["json-parse", "good.json"], { cwd: dir, ...quiet }), 0);
    assert.equal(await scanCommand(["json-parse", "bad.json"], { cwd: dir, ...quiet }), 1);
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("step 5: an app's package step is its release build, on the hosts that package, after its build", () => {
  const withApps = (host) => generateSteps(ROOT, { host, includeApps: true }).list;
  for (const [host, platform] of [["darwin", "mac"], ["win32", "win"]]) {
    const packaged = withApps(host).workspaces.filter((w) => (w.package ?? []).length);
    assert.ok(packaged.length > 0, `${host}: a nested app listed with --include-apps is packaged`);
    for (const w of packaged) assert.deepEqual(w.package, [`right-release build --platform ${platform}`], `${host}: ${w.dir}`);
  }
  assert.equal(withApps("linux").workspaces.filter((w) => (w.package ?? []).length).length, 0, "linux packages nothing");
  assert.equal(generateSteps(ROOT, { host: "darwin" }).list.workspaces.filter((w) => (w.package ?? []).length).length, 0, "RightKit's own list (no app at its root, nested apps left out) packages nothing");
});
