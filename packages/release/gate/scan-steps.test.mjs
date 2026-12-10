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

// orthic#36 proposal 77: the root Cargo workspace is one gate workspace per crate.
function threeCrates(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-crate-ws-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const write = (f, text) => { fs.mkdirSync(path.dirname(path.join(dir, f)), { recursive: true }); fs.writeFileSync(path.join(dir, f), text); };
  write("Cargo.toml", '[workspace]\nmembers = ["crates/*"]\n\n[workspace.dependencies]\nrk-c = { path = "crates/rk-c" }\n\n[patch.crates-io]\nvend = { path = "vendor/vend" }\n');
  write("Cargo.lock", "version = 4\n");
  write("rust-toolchain.toml", '[toolchain]\nchannel = "1.99.1"\n');
  write("crates/rk-a/Cargo.toml", '[package]\nname = "rk-a"\nversion = "0.1.0"\n\n[dependencies]\nrk-b = { path = "../rk-b" }\n');
  write("crates/rk-b/Cargo.toml", '[package]\nname = "rk-b"\nversion = "0.1.0"\n\n[dependencies]\nrk-c = { workspace = true }\n');
  write("crates/rk-c/Cargo.toml", '[package]\nname = "rk-c"\nversion = "0.1.0"\n');
  write("vendor/vend/Cargo.toml", '[package]\nname = "vend"\nversion = "0.1.0"\n');
  return dir;
}
const rootRows = {
  b: ["cargo clippy --profile release -p rk-a --locked", "cargo test --profile release -p rk-a --locked --no-run", "cargo clippy --profile release -p rk-b --locked", "cargo clippy --profile release -p rk-c --locked"],
  tests: ["cargo test --profile release -p rk-a --locked --no-fail-fast", "pnpm --dir packages/x run test"],
};

test("77: the root workspace splits into one workspace per crate, and none is called root", async (t) => {
  const { splitRootByCrate } = await import("./scan-steps.mjs");
  const split = splitRootByCrate(threeCrates(t), { id: "root", dir: ".", reads: ["."], ...rootRows });
  assert.deepEqual(split.map((w) => w.id), ["crate-rk-a", "crate-rk-b", "crate-rk-c", "npm"]);
  assert.ok(!split.some((w) => w.id === "root"));
  for (const w of split) assert.equal(w.dir, ".");
  const a = split.find((w) => w.id === "crate-rk-a");
  assert.deepEqual(a.b, rootRows.b.slice(0, 2));
  assert.deepEqual(a.tests, rootRows.tests.slice(0, 1));
  assert.deepEqual(split.find((w) => w.id === "npm").b, ["pnpm --dir packages/x run test"]);
  const rows = (k) => split.reduce((n, w) => n + w[k].length, 0);
  assert.equal(rows("b") + rows("tests"), rootRows.b.length + rootRows.tests.length, "no row is lost or doubled");
});

test("77: a crate reads its dependency two hops away (through [workspace.dependencies]), the root Cargo inputs and the patches", async (t) => {
  const { splitRootByCrate } = await import("./scan-steps.mjs");
  const root = threeCrates(t);
  fs.mkdirSync(path.join(root, ".cargo")); fs.writeFileSync(path.join(root, ".cargo/config.toml"), "");
  const split = splitRootByCrate(root, { id: "root", dir: ".", reads: ["."], ...rootRows });
  const a = split.find((w) => w.id === "crate-rk-a");
  assert.deepEqual(a.reads, [".cargo", "Cargo.lock", "Cargo.toml", "crates/rk-a", "crates/rk-b", "crates/rk-c", "rust-toolchain.toml", "vendor/vend"]);
  assert.deepEqual(split.find((w) => w.id === "crate-rk-c").reads, [".cargo", "Cargo.lock", "Cargo.toml", "crates/rk-c", "rust-toolchain.toml", "vendor/vend"]);
  // A file two hops away is under a path rk-a reads, so changing it changes rk-a's key; rk-c's own change does not touch rk-b's siblings.
  const under = (reads, file) => reads.some((r) => file === r || file.startsWith(`${r}/`));
  assert.ok(under(a.reads, "crates/rk-c/src/lib.rs"));
  assert.ok(!under(split.find((w) => w.id === "crate-rk-c").reads, "crates/rk-a/src/lib.rs"));
});

test("77: a row naming a crate with no folder is refused, never dropped", async (t) => {
  const { splitRootByCrate } = await import("./scan-steps.mjs");
  assert.throws(() => splitRootByCrate(threeCrates(t), { id: "root", dir: ".", b: ["cargo clippy -p rk-z"], tests: [] }), /rk-z/);
});

test("77: on this repository every Rust row of the step list sits in its crate's workspace, and the counts are unchanged", () => {
  const { list } = generateSteps(ROOT, { host: "linux" });
  assert.ok(!list.workspaces.some((w) => w.id === "root"));
  for (const w of list.workspaces.filter((x) => x.id.startsWith("crate-"))) {
    const name = w.id.slice("crate-".length);
    for (const step of [...w.b, ...w.tests]) assert.match(step, new RegExp(`(^|\\s)-p ${name}(\\s|$)`), `${w.id}: ${step}`);
    assert.ok(w.reads.includes("Cargo.lock") && w.reads.includes("Cargo.toml") && w.reads.includes("rust-toolchain.toml"), w.id);
  }
});
