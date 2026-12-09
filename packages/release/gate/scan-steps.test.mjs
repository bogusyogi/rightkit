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
  // An app's package step is a plain command; a crate's verified pack (step 6) is a step with its own reads.
  const appSteps = (w) => (w.package ?? []).filter((s) => typeof s === "string");
  for (const [host, platform] of [["darwin", "mac"], ["win32", "win"]]) {
    const packaged = withApps(host).workspaces.filter((w) => appSteps(w).length);
    assert.ok(packaged.length > 0, `${host}: a nested app listed with --include-apps is packaged`);
    for (const w of packaged) assert.deepEqual(appSteps(w), [`right-release build --platform ${platform}`], `${host}: ${w.dir}`);
  }
  assert.equal(withApps("linux").workspaces.filter((w) => appSteps(w).length).length, 0, "linux packages no app");
  assert.equal(generateSteps(ROOT, { host: "darwin" }).list.workspaces.filter((w) => appSteps(w).length).length, 0, "RightKit's own list (no app at its root, nested apps left out) packages no app");
});

test("step 6 (orthic#34 B): every publishable root crate is packed with cargo's verify build, in dependency order, keyed on its own reads", () => {
  const { list, carried } = generateSteps(ROOT, { host: "linux" });
  const root = list.workspaces.find((w) => w.dir === ".");
  const packs = (root.package ?? []).filter((s) => typeof s === "object");
  assert.ok(packs.length > 0, "the root workspace verifies its crates");
  const crateOf = (s) => /^cargo package --locked -p (\S+)$/.exec(s.cmd)?.[1];
  for (const s of packs) {
    assert.ok(crateOf(s), `a verified pack runs cargo package with its verify build (no --no-verify): ${s.cmd}`);
    assert.ok(s.reads.includes(`crates/${crateOf(s)}`) && s.reads.includes("Cargo.lock") && s.reads.includes("Cargo.toml"), `${s.cmd}: reads its own folder and the root's Cargo files`);
    assert.ok(!s.reads.includes("."), `${s.cmd}: never the whole repository`);
  }
  const order = packs.map(crateOf);
  const at = (name) => order.indexOf(name);
  // rightkit-agent-coding-tools requires rightkit-agent-policy by path: the dependency is verified first, and read.
  assert.ok(at("rightkit-agent-policy") >= 0 && at("rightkit-agent-policy") < at("rightkit-agent-coding-tools"));
  assert.ok(packs[at("rightkit-agent-coding-tools")].reads.includes("crates/rightkit-agent-policy"));
  assert.equal(new Set(order).size, order.length, "one verified pack per crate");
  const rows = carried.filter((r) => r.id.startsWith("package:"));
  assert.deepEqual(rows.map((r) => r.id.slice("package:".length)), order, "each verified pack is a carried row qualification can read");
  const skipped = generateSteps(ROOT, { host: "linux", skipCrates: ["rightkit-agent-policy"] }).list.workspaces.find((w) => w.dir === ".");
  assert.ok(!(skipped.package ?? []).some((s) => s.cmd?.endsWith(" rightkit-agent-policy")), "--skip-crate leaves its verified pack out too");
});
