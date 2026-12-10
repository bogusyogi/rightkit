import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { CLASS_A_RULES, cargoReadSet, generateSteps, plan, scanCommand } from "./scan-steps.mjs";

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
    const stepCount = list.workspaces.reduce((n, w) => n + w.b.length + w.tests.length, 0);
    for (const w of list.workspaces) for (const step of w.b) assert.ok((step.match(/ --no-run\b/g) ?? []).length <= 1, `${host}: ${step}`);
    const rustTests = planned.scans.filter((x) => x.class === "B" && x.tool === "cargo" && x.args[0] === "test" && !x.args.includes("--no-run")).length;
    assert.equal(stepCount, planned.scans.filter((x) => x.class === "B").length + rustTests, `${host}: one step per Class B row, and a Rust test row twice (built, then run)`);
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

test("a sub-folder Cargo workspace reads every path crate it resolves, its [patch] crates and the files they include, and no more", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-reads-"));
  const put = (f, text) => { fs.mkdirSync(path.dirname(path.join(dir, f)), { recursive: true }); fs.writeFileSync(path.join(dir, f), text); };
  put("app/Cargo.toml", '[workspace]\nmembers = ["shell", "parts/*"]\n[patch.crates-io]\nv = { path = "../vendor/v" }\n');
  put("app/shell/Cargo.toml", '[package]\nname = "shell"\n[dependencies]\na = { path = "../../crates/a" }\n[dev-dependencies]\nt = { path = "../../crates/t" }\n');
  put("app/shell/src/lib.rs", 'const X: &str = include_str!("../../../fixtures/x.json");\nconst Y: &str = include_str!("inside.txt");\n');
  put("app/parts/p/Cargo.toml", '[package]\nname = "p"\n[target.\'cfg(windows)\'.dependencies]\nw = { path = "../../../crates/w" }\n');
  put("crates/a/Cargo.toml", '[package]\nname = "a"\n[dependencies]\nb = { path = "../b" }\noff = { path = "../off", optional = true }\n[dev-dependencies]\nd = { path = "../d" }\n');
  put("crates/a/src/lib.rs", 'const Z: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/z.bin"));\n');
  for (const name of ["b", "off", "d", "t", "w"]) put(`crates/${name}/Cargo.toml`, `[package]\nname = "${name}"\n`);
  put("vendor/v/Cargo.toml", '[package]\nname = "v"\n');
  put("fixtures/x.json", "{}"); put("fixtures/z.bin", "z"); put("fixtures/unused.json", "{}");
  const lockOf = (names) => names.map((n) => `[[package]]\nname = "${n}"\nversion = "0.1.0"\n`).join("\n") + '[[package]]\nname = "serde"\nversion = "1.0.0"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n';
  put("app/Cargo.lock", lockOf(["shell", "p", "a", "b", "t", "w", "v"]));
  const tracked = (() => { const out = []; const walk = (d) => { for (const e of fs.readdirSync(path.join(dir, d), { withFileTypes: true })) { const f = d ? `${d}/${e.name}` : e.name; if (e.isDirectory()) walk(f); else out.push(f); } }; walk(""); return out.sort(); })();
  // `off` is optional and not in the lock; `d` is a dev-dependency of a crate reached by path, which Cargo never builds.
  assert.deepEqual(cargoReadSet(dir, "app", tracked), ["app", "crates/a", "crates/b", "crates/t", "crates/w", "fixtures/x.json", "fixtures/z.bin", "vendor/v"]);
  fs.rmSync(dir, { recursive: true, force: true });
});

test("e2e-app's step list reads the RightKit crates it links and declares the front end its setup builds", () => {
  for (const host of ["linux", "darwin", "win32"]) {
    const w = generateSteps(ROOT, { host }).list.workspaces.find((x) => x.dir === "e2e-app");
    assert.ok(w, `${host}: e2e-app is a workspace`);
    for (const r of ["e2e-app", "crates/rightkit-tauri-shell", "crates/rightkit-logs", "vendor/citationberg"]) assert.ok(w.reads.includes(r), `${host}: reads ${r}`);
    assert.ok(w.reads.some((r) => r.startsWith("contracts/fixtures/")), `${host}: reads the contract fixtures the engine includes`);
    const build = w.setup.find((s) => s.cmd === "pnpm build");
    assert.deepEqual(build.outputs, ["dist"], `${host}: the front-end build declares dist`);
  }
});
