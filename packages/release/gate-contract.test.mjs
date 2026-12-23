// Behaviour tests from the acceptance set of docs/GATE-CONTRACT.md: executor routing per origin, the local-build execution
// policy, class A running before any compile (runScans) and which checkout target directory an npm test that reaches Cargo
// is bound to (planScans). The rows that drove the old gate's door were removed with it (98ae420ec).
import "./test-support/broker-guard.mjs";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { spawnSync } from "./background-process.mjs";
import { cargoReachOf, planScans } from "./deterministic-scans.mjs";
import { EXECUTOR_KINDS, resolveExecutor } from "./gate-executor.mjs";
import { directPlatform, managedRuntimeClient, runCargoSync } from "./managed-cargo.mjs";
import { brokerManagedHost, managedCargoShimOnPath } from "./cargo-contract.mjs";
import { resolveCommand } from "./command-resolve.mjs";
import { isNestedBrokerContext } from "./stage-sidecar.mjs";
import { buildLaunch } from "./build-launch.mjs";
import { scratchHome } from "./test-support/scratch-env.mjs";
import { needsRealHost } from "./test-support/real-host.mjs";
import { GITHUB_ACTIONS_ONLY, GITHUB_ACTIONS_ONLY_ERROR, LOCAL_BUILD_FILE, assertReleaseExecutionAllowed } from "./execution-policy.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO = path.resolve(HERE, "..", "..");
const read = (rel) => fs.readFileSync(path.join(REPO, rel), "utf8");
function tmp(t, prefix) {
  const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), prefix)));
  t.after(() => fs.rmSync(d, { recursive: true, force: true }));
  return d;
}
function write(root, files) {
  for (const [name, body] of Object.entries(files)) { const p = path.join(root, ...name.split("/")); fs.mkdirSync(path.dirname(p), { recursive: true }); fs.writeFileSync(p, body); }
}

const CELLS = {
  "R-M": { host: "mac", product: "rightkit" }, "R-D": { host: "dell", product: "rightkit" }, "R-L": { host: "linux", product: "rightkit" },
  "P-M": { host: "mac", product: "private" }, "P-D": { host: "dell", product: "private" }, "P-L": { host: "linux", product: "private" },
  "A-M": { host: "mac", product: "public" }, "A-D": { host: "dell", product: "public" }, "A-L": { host: "linux", product: "public" },
};

// ---- executor routing per origin (the route half of each cell) ------------------------------------------------------------------------
const HOSTS = {
  mac: { platform: "darwin", env: { RIGHTKIT_BUILD_BROKER_SOCKET: "/Volumes/D/.rightkit-managed/broker.sock", PATH: "/Volumes/D/.rightkit-managed/agent-bin:/usr/bin" }, rustright: "/Volumes/D/.rightkit-managed/agent-bin/rustright" },
  dell: { platform: "win32", env: { RIGHTKIT_BUILD_BROKER_SOCKET: "\\\\.\\pipe\\rustright-broker", PATH: "D:\\.rightkit-managed\\agent-bin;C:\\Windows" }, rustright: "D:\\.rightkit-managed\\agent-bin\\rustright.cmd" },
  linux: { platform: "linux", env: { PATH: "/usr/local/bin:/usr/bin" }, rustright: null },
};
const route = (host, { rustrightOnPath = true, env = {} } = {}) => {
  const h = HOSTS[host];
  return resolveExecutor({ env: { ...h.env, ...env }, platform: h.platform, exists: () => false, readFile: () => "", which: (cmd) => (cmd === "rustright" && rustrightOnPath && (h.rustright || env.__rustright) ? [h.rustright ?? env.__rustright] : []) });
};

test("[behavior] executor: Mac and Dell route through the broker (the route half of the six M/D cells; the product does not enter executor selection)", () => {
  for (const [id, cell] of Object.entries(CELLS)) if (cell.host !== "linux") assert.deepEqual(route(cell.host), { kind: "broker", cargo: ["rustright", "cargo"] }, id);
  assert.deepEqual([...EXECUTOR_KINDS].sort(), ["broker", "direct", "refuse"]);
});

test("[behavior] executor: a Mac or Dell managed host whose broker is unreachable is refused, never routed direct", () => {
  for (const host of ["mac", "dell"]) { const r = route(host, { rustrightOnPath: false }); assert.equal(r.kind, "refuse", host); assert.equal(r.cargo, null); assert.match(r.problem, /never compiles around the broker/); }
});
test("[behavior] executor: a Linux host with no broker runs direct", () => {
  const kindOf = (r) => ({ kind: r.kind, cargo: r.cargo });
  for (const [id, cell] of Object.entries(CELLS)) if (cell.host === "linux") assert.deepEqual(kindOf(route("linux")), { kind: "direct", cargo: ["cargo"] }, id);
});
test("[behavior] executor: a Linux host always runs direct, even with RustRight on PATH, a broker socket variable or a managed cargo shim (contract §1 'One entry')", () => {
  const kindOf = (r) => ({ kind: r.kind, cargo: r.cargo });
  assert.deepEqual(kindOf(route("linux", { env: { __rustright: "/usr/local/bin/rustright" } })), { kind: "direct", cargo: ["cargo"] });
  assert.deepEqual(kindOf(route("linux", { env: { RIGHTKIT_BUILD_BROKER_SOCKET: "/run/rustright.sock" } })), { kind: "direct", cargo: ["cargo"] });
  const shim = resolveExecutor({ env: { PATH: "/home/a/.rightkit-managed/agent-bin:/usr/bin", RIGHTKIT_DATA_ROOT: "/home/a/.rightkit-managed" }, platform: "linux", exists: () => true, readFile: () => "cargo-guard.mjs", which: (c) => (c === "cargo" ? ["/home/a/.rightkit-managed/agent-bin/cargo"] : []) });
  assert.equal(shim.kind, "direct");
  assert.deepEqual(shim.cargo, ["cargo"]);
  assert.equal(shim.env.PATH, "/usr/bin", "the managed shim's directory is taken off PATH, so `cargo` is the real toolchain");
});

// These two simulate a Linux host in-process: a colon-separated PATH of real fixture directories and POSIX paths. On a
// Windows runner the fixture directories carry a drive letter ("D:\\..."), which a colon PATH cannot hold, so they run
// on Mac and Linux only; the platform functions they call are pure, so the Windows controls run there too.
const POSIX_HOST_ONLY = process.platform === "win32" && "simulates a Linux host (colon PATH of real fixture directories)";
test("[behavior] Linux direct holds in every managed-cargo helper, whatever control root, socket or shim the environment names (Mac control broker-managed)", { skip: POSIX_HOST_ONLY }, (t) => {
  // An environment that makes a Mac broker-managed: a control root holding runtime-current/rustright, a broker socket, the agent-bin shim first.
  const dir = tmp(t, "rk-gc-helpers-");
  const control = path.join(dir, "control"); const agentBin = path.join(dir, ".rightkit-managed", "agent-bin"); const toolchain = path.join(dir, "toolchain");
  write(control, { "runtime-current/rustright": "#!/bin/sh\n" }); write(agentBin, { cargo: "#!/bin/sh\n# cargo-guard.mjs\n" }); write(toolchain, { cargo: "#!/bin/sh\n" });
  const env = { RIGHTKIT_CONTROL_ROOT: control, RIGHTKIT_DATA_ROOT: control, RIGHTKIT_BUILD_BROKER_SOCKET: path.join(control, "broker.sock"), PATH: `${agentBin}:${toolchain}:/usr/bin`, HOME: dir };
  assert.equal(directPlatform("linux"), true); assert.equal(directPlatform("darwin"), false); assert.equal(directPlatform("win32"), false);
  assert.equal(managedRuntimeClient(env, "linux"), undefined, "Linux finds no broker client");
  assert.equal(managedRuntimeClient(env, "darwin"), path.join(control, "runtime-current", "rustright"), "control: the same env on a Mac finds it");
  assert.equal(brokerManagedHost(env, "linux"), false); assert.equal(brokerManagedHost(env, "darwin"), true);
  assert.equal(managedCargoShimOnPath(env, "linux"), false); assert.equal(managedCargoShimOnPath(env, "darwin"), true);
  const launches = [];
  const record = (command, args, options) => { launches.push({ command, args, PATH: options?.env?.PATH }); return { status: 0, stdout: "", stderr: "" }; };
  runCargoSync(["metadata", "--format-version", "1"], { env }, { platform: "linux", spawn: record });
  assert.equal(launches[0].command, "cargo", "Linux runs the real cargo, never the client");
  assert.deepEqual(launches[0].args, ["metadata", "--format-version", "1"]);
  assert.equal(launches[0].PATH, `${toolchain}:/usr/bin`, "the agent-bin shim directory is off PATH");
  // A compiling command: non-compiling cargo runs direct on a Mac too (21281d567).
  runCargoSync(["build"], { env }, { platform: "darwin", spawn: record, exists: (p) => p === path.join(control, "runtime-current", "rustright") || p === env.RIGHTKIT_BUILD_BROKER_SOCKET });
  assert.equal(launches[1].command, path.join(control, "runtime-current", "rustright"), "control: on a Mac the broker client runs");
  const exec = resolveExecutor({ env, platform: "linux", exists: fs.existsSync, readFile: (f) => fs.readFileSync(f, "utf8"), which: () => [path.join(agentBin, "cargo")] });
  assert.equal(exec.kind, "direct"); assert.equal(exec.env.PATH, `${toolchain}:/usr/bin`);
});

test("[behavior] Linux direct holds at every launch boundary: sidecar host probe, nested-broker check, configured rustright commands (Mac/Windows controls)", { skip: POSIX_HOST_ONLY }, (t) => {
  const dir = tmp(t, "rk-gc-launch-");
  const agentBin = path.join(dir, ".rightkit-managed", "agent-bin"); const toolchain = path.join(dir, "toolchain");
  write(agentBin, { cargo: "#!/bin/sh\n# cargo-guard.mjs\n", rustright: "#!/bin/sh\n" }); write(toolchain, { cargo: "#!/bin/sh\n", rustc: "#!/bin/sh\n" });
  const env = { PATH: `${agentBin}:${toolchain}:/usr/bin`, RIGHTKIT_BUILD_BROKER_SOCKET: path.join(dir, "broker.sock"), HOME: dir };
  // Sidecar host probe and configured commands: rustright cargo|rustc|rustdoc run the real tool on Linux, shims off PATH.
  for (const tool of ["cargo", "rustc", "rustdoc"]) {
    const r = resolveCommand("rustright", [tool, "-vV"], { root: dir, env, platform: "linux" });
    assert.deepEqual([r.command, r.args], [tool, ["-vV"]], tool);
    assert.equal(r.env.PATH, `${toolchain}:/usr/bin`, `${tool}: agent-bin off PATH`);
  }
  assert.throws(() => resolveCommand("rustright", ["quiet", "acquire"], { root: dir, env, platform: "linux" }), /no direct form/);
  // Nested-broker check: a broker socket variable means nothing on Linux.
  const tauri = { ...env, TAURI_ENV_PLATFORM: "linux" };
  assert.equal(isNestedBrokerContext(tauri, "linux"), false);
  assert.equal(isNestedBrokerContext(tauri, "darwin"), true, "control: on a Mac it is a nested broker context");
  const heavy = { PATH: "/usr/bin", TAURI_ENV_PLATFORM: "linux", RIGHTSUITE_HEAVY_WORK_OWNER: "1" };
  assert.equal(isNestedBrokerContext(heavy, "linux"), false, "heavy-command's owner flag means no broker on Linux either");
  assert.equal(isNestedBrokerContext(heavy, "darwin"), true, "control: Mac heavy owner inside Tauri is nested");
  assert.equal(isNestedBrokerContext(heavy, "win32"), true, "control: Windows heavy owner inside Tauri is nested");
  // The one build door: configured rustright cargo runs cargo directly with shims off PATH; plain cargo carries the same env.
  const exists = (p) => fs.existsSync(p);
  const viaDoor = buildLaunch("rustright", ["cargo", "build", "--locked"], { env, platform: "linux", exists });
  assert.deepEqual([viaDoor.command, viaDoor.args, viaDoor.env?.PATH], ["cargo", ["build", "--locked"], `${toolchain}:/usr/bin`]);
  const plain = buildLaunch("cargo", ["build"], { env, platform: "linux", exists });
  assert.deepEqual([plain.command, plain.env?.PATH], ["cargo", `${toolchain}:/usr/bin`]);
  assert.throws(() => buildLaunch("rustright", ["run", "rightkit-qa"], { env, platform: "linux", exists }), /no broker on this linux host/);
  const clientDir = path.join(dir, "client"); write(clientDir, { rustright: "#!/bin/sh\n" }); fs.chmodSync(path.join(clientDir, "rustright"), 0o755);
  const macControl = buildLaunch("cargo", ["build"], { env: { ...env, PATH: `${clientDir}:/usr/bin` }, platform: "darwin", exists });
  assert.deepEqual([macControl.command, macControl.args[0]], [path.join(clientDir, "rustright"), "cargo"], "control: on a Mac cargo is a broker job");
});

test("[behavior] E10: the executor has no caller input, so a human and a managed agent route the same way", () => {
  // resolveExecutor reads only the host (env, platform, PATH, files): an agent marker in the environment changes nothing.
  for (const host of ["mac", "dell", "linux"]) assert.deepEqual(route(host, { env: { CLAUDECODE: "1", RIGHTKIT_AGENT: "1" } }), route(host), host);
});

// ---- host policy per product: the execution policy right-release enforces before any local build ----------------------------------------
// assertReleaseExecutionAllowed (execution-policy.mjs) is what cli/right-release.mjs calls before compiling; the
// build-control hook mirrors it (githubActionsOnlyViolation). A public (Orthic-Labs) app declares compile=github-actions-only in
// .rightgit.json and may build locally only with a .rightkit-local-build.json grant naming exactly its origin.
function policyApp(t, { origin, rightgit, grant }) {
  const root = tmp(t, "rk-gc-policy-");
  write(root, { ".git/config": origin ? `[remote "origin"]\n\turl = ${origin}\n` : "" });
  if (rightgit) write(root, { ".rightgit.json": JSON.stringify(rightgit) });
  if (grant) write(root, { [LOCAL_BUILD_FILE]: JSON.stringify(grant) });
  return root;
}
test("[behavior] host policy: a private app compiles locally; a public app needs its local-build grant or CI; RightKit's grant allows it", (t) => {
  const local = { GITHUB_ACTIONS: "" };
  const privateApp = policyApp(t, { origin: "git@github.com:bogusyogi/someapp.git" });
  assert.equal(assertReleaseExecutionAllowed({ cwd: privateApp, environment: local }).compile, null);
  const publicApp = policyApp(t, { origin: "git@github.com:Orthic-Labs/someapp.git", rightgit: { compile: GITHUB_ACTIONS_ONLY } });
  assert.throws(() => assertReleaseExecutionAllowed({ cwd: publicApp, environment: local }), (e) => e.code === GITHUB_ACTIONS_ONLY_ERROR);
  assert.equal(assertReleaseExecutionAllowed({ cwd: publicApp, environment: { GITHUB_ACTIONS: "true" } }).compile, GITHUB_ACTIONS_ONLY);
  const granted = policyApp(t, { origin: "git@github.com:Orthic-Labs/someapp.git", rightgit: { compile: GITHUB_ACTIONS_ONLY }, grant: { allow: "build-test-publish", repository: "Orthic-Labs/someapp" } });
  assert.equal(assertReleaseExecutionAllowed({ cwd: granted, environment: local }).compile, GITHUB_ACTIONS_ONLY);
  const wrongGrant = policyApp(t, { origin: "git@github.com:Orthic-Labs/someapp.git", rightgit: { compile: GITHUB_ACTIONS_ONLY }, grant: { allow: "build-test-publish", repository: "Orthic-Labs/other" } });
  assert.throws(() => assertReleaseExecutionAllowed({ cwd: wrongGrant, environment: local }), (e) => e.code === GITHUB_ACTIONS_ONLY_ERROR);
  // RightKit itself: its committed grant names its own origin.
  const rk = JSON.parse(read(LOCAL_BUILD_FILE));
  assert.equal(rk.allow, "build-test-publish");
});

// ---- E1: class A first, with real subprocesses ----------------------------------------------------------------------------------------
// A driver runs runScans in a child process without the test harness's broker guard (it would stop the launches the test must observe).
// Fakes for cargo and a test script write sentinels when launched; class A is red (node --check of a broken file) or green.
function e1Fixture(t, { red }) {
  const dir = tmp(t, "rk-gc-e1-");
  const bin = path.join(dir, "bin"); fs.mkdirSync(bin);
  const compiled = path.join(dir, "compile-ran"); const tested = path.join(dir, "test-ran");
  if (process.platform === "win32") write(bin, { "cargo.cmd": `@if "%1"=="--version" (echo cargo 1.99.0-fake) else (echo %*> "${compiled}")\r\n` });
  else { write(bin, { cargo: `#!/bin/sh\nif [ "$1" = "--version" ]; then echo "cargo 1.99.0-fake"; else echo "$*" > '${compiled}'; fi\n` }); fs.chmodSync(path.join(bin, "cargo"), 0o755); }
  write(dir, { "content/src/a.mjs": red ? "export const = ;\n" : "export const a = 1;\n" });
  const plan = {
    schema: "fixture", roots: { contentRoot: path.join(dir, "content"), liveRoot: path.join(dir, "content") }, changed: ["src/a.mjs"], notes: [], deferred: [],
    scans: [
      { id: "node-check:src/a.mjs", class: "A", tool: "node", args: ["--check", "src/a.mjs"], root: "content", command: "node --check src/a.mjs" },
      { id: "check:fixture", class: "B", tool: "cargo", args: ["check", "--locked"], root: "live", command: "cargo check --locked" },
      { id: "test:npm:fixture", class: "B", kind: "test", executes: true, tool: "node", args: ["-e", `require("node:fs").writeFileSync(${JSON.stringify(tested)}, "ran"); console.log("# pass 1"); console.log("# fail 0")`], root: "live", command: "node -e <test>" },
    ],
  };
  const driver = path.join(dir, "driver.mjs");
  fs.writeFileSync(driver, `const { runScans } = await import(${JSON.stringify(pathToFileURL(path.join(HERE, "deterministic-scans.mjs")).href)});
const plan = ${JSON.stringify(plan)};
const r = await runScans(plan, { classes: ["A", "B"], jobs: 1 });
console.log(JSON.stringify(r.scans.map((s) => ({ id: s.id, status: s.status, code: s.code ?? null }))));\n`);
  const env = { ...process.env, NODE_OPTIONS: "", PATH: `${bin}${path.delimiter}${process.env.PATH}` };
  const r = spawnSync(process.execPath, [driver], { env, encoding: "utf8", cwd: dir });
  const rows = JSON.parse(String(r.stdout).trim().split(/\r?\n/).pop() || "[]");
  return { rows, compiled: fs.existsSync(compiled), tested: fs.existsSync(tested), stderr: r.stderr };
}

test("[behavior] E1: a red class A starts no compile and no later-stage scan (real subprocesses, sentinel fakes)", { skip: needsRealHost("runs stand-in programs named cargo, which the closed setting refuses") }, (t) => {
  const red = e1Fixture(t, { red: true });
  const by = Object.fromEntries(red.rows.map((r) => [r.id, r]));
  assert.equal(by["node-check:src/a.mjs"]?.status, "fail", red.stderr);
  assert.equal(by["check:fixture"]?.status, "not-run");
  assert.equal(by["test:npm:fixture"]?.status, "not-run");
  assert.equal(red.compiled, false, "no compile launched");
  assert.equal(red.tested, false, "no post-class-A test launched");
  // Control: the same plan with class A green launches both, so the sentinels would have shown a launch.
  const green = e1Fixture(t, { red: false });
  assert.equal(Object.fromEntries(green.rows.map((r) => [r.id, r.status]))["node-check:src/a.mjs"], "pass", green.stderr);
  assert.equal(green.compiled, true, "control: the fake compiler is reachable");
  assert.equal(green.tested, true, "control: the later-stage test is reachable");
});

test("[behavior] E1: a class A row that executes repository code (lint, generator) and launches a compiler is refused by the launch guard", { skip: needsRealHost("runs stand-in programs named cargo, which the closed setting refuses") }, (t) => {
  // A non-test class A row with executes:true, like eslint or generated-docs, whose code spawns `cargo build`: the guard refuses it before the
  // fake cargo runs. Real child process, harness broker guard dropped; control: the same row unguarded (class B) does launch the fake.
  const dir = tmp(t, "rk-gc-exec-");
  const bin = path.join(dir, "bin"); fs.mkdirSync(bin);
  const ran = path.join(dir, "compile-ran");
  if (process.platform === "win32") write(bin, { "cargo.cmd": `@echo %*> "${ran}"\r\n` });
  else { write(bin, { cargo: `#!/bin/sh\necho "$*" > '${ran}'\n` }); fs.chmodSync(path.join(bin, "cargo"), 0o755); }
  write(dir, { "content/gen.mjs": `const r = (await import("${"node:child" + "_process"}")).spawnSync('cargo', ['build'], { shell: true, stdio: 'inherit' }); process.exit(r.status ?? 1);\n` });
  const runWith = (cls) => {
    const plan = { schema: "fixture", roots: { contentRoot: path.join(dir, "content"), liveRoot: path.join(dir, "content") }, changed: ["gen.mjs"], notes: [], deferred: [],
      scans: [{ id: "node-check:gen.mjs", class: "A", tool: "node", args: ["--check", "gen.mjs"], root: "content", command: "node --check gen.mjs" },
        { id: "generated-docs", class: cls, executes: true, tool: "node", args: ["gen.mjs"], root: "live", command: "node gen.mjs" }] };
    const driver = path.join(dir, `driver-${cls}.mjs`);
    fs.writeFileSync(driver, `const { runScans } = await import(${JSON.stringify(pathToFileURL(path.join(HERE, "deterministic-scans.mjs")).href)});
const r = await runScans(${JSON.stringify(plan)}, { classes: ["A", "B"], jobs: 1 });
console.log(JSON.stringify(r.scans.map((s) => ({ id: s.id, status: s.status, detail: String(s.detail ?? "").slice(0, 400) }))));\n`);
    const r = spawnSync(process.execPath, [driver], { env: { ...process.env, NODE_OPTIONS: "", PATH: `${bin}${path.delimiter}${process.env.PATH}` }, encoding: "utf8", cwd: dir });
    return JSON.parse(String(r.stdout).trim().split(/\r?\n/).pop() || "[]").find((s) => s.id === "generated-docs");
  };
  const guarded = runWith("A");
  assert.equal(guarded?.status, "fail");
  assert.match(guarded.detail, /class A refuses a compile\/emit launch \(cargo\)/);
  assert.equal(fs.existsSync(ran), false, "no compile launched under class A");
  const control = runWith("B");
  assert.equal(fs.existsSync(ran), true, `control: unguarded, the row launches the fake cargo (${JSON.stringify(control)})`);
});

test("[behavior] §1 4c review: an npm test that reaches cargo during a snapshot compile writes to the checkout's target directory (real pnpm -> script -> cargo chain), or is refused before launch when its workspace cannot be proven", { skip: process.platform === "win32" ? "POSIX fake cargo" : false }, (t) => {
  const dir = tmp(t, "rk-gc-4c-npm-");
  const snap = path.join(dir, "snap"); const checkoutTarget = path.join(dir, "checkout", "target");
  write(snap, {
    "Cargo.toml": '[workspace]\nmembers = ["crates/*"]\n', "crates/core/Cargo.toml": '[package]\nname = "core"\nversion = "0.1.0"\n', "crates/core/src/lib.rs": "\n",
    "package.json": '{"name":"root","private":true}\n', "pnpm-workspace.yaml": "packages:\n  - packages/*\n",
    "packages/app/package.json": '{"name":"app","private":true,"scripts":{"test":"cargo test --locked"}}\n',
    "packages/redirect/package.json": '{"name":"redirect","private":true,"scripts":{"test":"cargo test --locked --manifest-path ../../crates/core/Cargo.toml"}}\n',
  });
  write(path.join(dir, "outside"), { "packages/lonely/package.json": "{}\n" });
  const files = ["Cargo.toml", "crates/core/Cargo.toml", "crates/core/src/lib.rs", "package.json", "pnpm-workspace.yaml", "packages/app/package.json", "packages/redirect/package.json"];
  const plan = planScans({ changed: files, contentRoot: snap, liveRoot: snap, trustedRoot: snap, includeTests: true, quietTests: "local", tier: "compile", cargoCommand: ["cargo"],
    rustUnits: [{ name: "core", dir: "crates/core", crate: "core", cargoDir: "." }], npmUnits: [{ name: "app", dir: "packages/app" }, { name: "redirect", dir: "packages/redirect" }], npmRoots: ["."],
    liveExecution: true, targetDirs: { ".": checkoutTarget }, platform: process.platform });
  const app = plan.scans.find((s) => s.id === "test:npm:app");
  assert.ok(app, `test:npm:app is planned (${plan.scans.map((s) => s.id).join(", ")})`);
  assert.equal(app.env.CARGO_TARGET_DIR, checkoutTarget, "bound to the enclosing workspace's checkout target directory");
  assert.equal(plan.scans.some((s) => s.id === "test:npm:redirect"), false, "a script that redirects cargo is never launched");
  assert.ok(plan.scans.some((s) => s.internal === "refuse" && /npm unit redirect: .*the path to cargo \(test\) redirects it/.test(s.detail)), "it is refused with the reason");
  // The real chain: pnpm runs the package's test script, which runs cargo; the fake cargo records the directory it was given.
  const pnpm = spawnSync(process.platform === "win32" ? "where" : "which", ["pnpm"], { encoding: "utf8" });
  if (pnpm.status !== 0) { t.diagnostic("no pnpm on this host: the planned env was checked, the nested launch was not"); return; }
  const toolDir = path.join(dir, "bin");
  write(toolDir, { cargo: `#!/bin/sh\necho "cargo $* CARGO_TARGET_DIR=$CARGO_TARGET_DIR" >> '${path.join(dir, "cargo-ran")}'\nexit 0\n` });
  fs.chmodSync(path.join(toolDir, "cargo"), 0o755);
  const r = spawnSync(app.tool, app.args, { cwd: snap, encoding: "utf8", env: { ...process.env, ...scratchHome(t), ...app.env, PATH: `${toolDir}:${process.env.PATH}`, NODE_OPTIONS: "" } });
  assert.equal(r.status, 0, `${r.stdout}\n${r.stderr}`);
  const ran = fs.readFileSync(path.join(dir, "cargo-ran"), "utf8").trim();
  assert.equal(ran, `cargo test --locked CARGO_TARGET_DIR=${checkoutTarget}`, "the nested cargo wrote to the checkout's target directory, not the snapshot's");
  assert.equal(fs.existsSync(path.join(snap, "target")), false);
});

test("[behavior] §1 4c review: an npm unit with no enclosing Cargo workspace that reaches cargo is refused before launch on a snapshot compile", () => {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gc-4c-npm2-")));
  try {
    write(dir, { "package.json": '{"name":"root","private":true}\n', "pnpm-workspace.yaml": "packages:\n  - tools/*\n", "tools/x/package.json": '{"name":"x","private":true,"scripts":{"test":"cargo build"}}\n' });
    const plan = planScans({ changed: ["package.json", "pnpm-workspace.yaml", "tools/x/package.json"], contentRoot: dir, liveRoot: dir, trustedRoot: dir, includeTests: true, quietTests: "local", tier: "compile", cargoCommand: ["cargo"],
      rustUnits: [], npmUnits: [{ name: "x", dir: "tools/x" }], npmRoots: ["."], liveExecution: true, targetDirs: {}, platform: process.platform });
    assert.equal(plan.scans.some((s) => s.id === "test:npm:x"), false);
    assert.ok(plan.scans.some((s) => s.internal === "refuse" && /npm unit x: .*reaches cargo from tools\/x, which no Cargo\.toml encloses/.test(s.detail)), plan.scans.map((s) => `${s.id} ${s.detail ?? ""}`).join("\n"));
    // Without a snapshot compile (no targetDirs) nothing changes: the row is planned as before.
    const live = planScans({ changed: ["package.json", "pnpm-workspace.yaml", "tools/x/package.json"], contentRoot: dir, liveRoot: dir, trustedRoot: dir, includeTests: true, quietTests: "local", tier: "compile", cargoCommand: ["cargo"],
      rustUnits: [], npmUnits: [{ name: "x", dir: "tools/x" }], npmRoots: ["."], liveExecution: true, platform: process.platform });
    assert.equal(live.scans.some((s) => s.id === "test:npm:x"), true);
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("[behavior] §1 4c review (target binding): only what a test reaches decides; a JS-only build needs no Cargo, an unreached script's cd blocks nothing, and a build hop into another package binds that package's workspace", () => {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gc-4c-reach-")));
  try {
    write(dir, {
      "package.json": '{"name":"root","private":true}\n', "pnpm-workspace.yaml": "packages:\n  - packages/*\n  - native\n",
      // A: JS-only: builds with its own build script, then tests; no Cargo anywhere it reaches.
      "packages/js/package.json": '{"name":"js","private":true,"scripts":{"build":"tsc -p .","test":"pnpm run build && node --test"}}\n',
      // B: its test runs cargo directly; an unrelated release script cd's elsewhere and must not block it.
      "packages/rs/package.json": '{"name":"rs","private":true,"scripts":{"test":"cargo test --locked","release":"cd dist && cargo publish"}}\n',
      // C: its test builds the separate native package, whose build runs cargo in the native workspace.
      "packages/hop/package.json": '{"name":"hop","private":true,"scripts":{"test":"pnpm --dir ../../native run build && tsc --noEmit"}}\n',
      "native/package.json": '{"name":"native","private":true,"scripts":{"build":"cargo build --locked"}}\n',
      "native/Cargo.toml": '[workspace]\nmembers = []\n', "Cargo.toml": '[workspace]\nmembers = ["packages/rs"]\n', "packages/rs/Cargo.toml": '[package]\nname = "rs"\nversion = "0.1.0"\n',
    });
    const files = ["package.json", "pnpm-workspace.yaml", "packages/js/package.json", "packages/rs/package.json", "packages/hop/package.json", "native/package.json", "native/Cargo.toml", "Cargo.toml", "packages/rs/Cargo.toml"];
    const npmUnits = [{ name: "js", dir: "packages/js" }, { name: "rs", dir: "packages/rs" }, { name: "hop", dir: "packages/hop" }, { name: "native", dir: "native" }];
    const plan = (targetDirs, rustUnits) => planScans({ changed: files, contentRoot: dir, liveRoot: dir, trustedRoot: dir, includeTests: true, quietTests: "local", tier: "compile", cargoCommand: ["cargo"],
      rustUnits, npmUnits, npmRoots: ["."], liveExecution: true, targetDirs, platform: process.platform });
    const row = (p, n) => p.scans.find((s) => s.id === `test:npm:${n}`);
    const refusedFor = (p, n) => p.scans.find((s) => s.internal === "refuse" && new RegExp(`npm unit ${n}:`).test(s.detail))?.detail ?? null;
    // JS-only repository (no Cargo workspace at all): nothing is bound and nothing refused.
    const jsOnly = plan({}, []);
    assert.ok(row(jsOnly, "js"), "a JS-only build test is planned"); assert.equal(row(jsOnly, "js").env.CARGO_TARGET_DIR, undefined); assert.equal(refusedFor(jsOnly, "js"), null);
    // With Rust: each test binds exactly the workspace it reaches.
    const targets = { ".": "/checkout/target", native: "/checkout/native/target" };
    const p = plan(targets, [{ name: "rs", dir: "packages/rs", crate: "rs", cargoDir: "." }]);
    // With Rust in the repository, `node --test` may start cargo from test code the scripts do not show: refused (fail-closed allowlist).
    assert.equal(row(p, "js"), undefined); assert.match(refusedFor(p, "js") ?? "", /runs `node --test` \(node\), which this check cannot follow/);
    assert.equal(row(p, "rs")?.env.CARGO_TARGET_DIR, "/checkout/target", `the unreached release script's cd blocks nothing (${refusedFor(p, "rs")})`);
    assert.equal(row(p, "hop")?.env.CARGO_TARGET_DIR, "/checkout/native/target", `the --dir hop binds the native workspace, not the unit's (${refusedFor(p, "hop")})`);
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("[behavior] §1 4c review (mixed reach): a test that reaches cargo in two workspaces is refused before launch; every reach in one workspace still binds it", () => {
  // Root review of 431fbeae: only the first call was read, so `cargo test && pnpm --dir native run build` bound the enclosing workspace's
  // CARGO_TARGET_DIR for the whole test and native's independent build wrote into it.
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-gc-4c-mixed-")));
  try {
    write(dir, {
      "package.json": '{"name":"root","private":true}\n', "pnpm-workspace.yaml": "packages:\n  - packages/*\n  - native\n",
      // Direct cargo in the enclosing workspace, then a build hop into the independent native workspace.
      "packages/mix/package.json": '{"name":"mix","private":true,"scripts":{"test":"cargo test --locked && pnpm --dir ../../native run build"}}\n',
      // Two build hops, each into a different workspace.
      "packages/twohop/package.json": '{"name":"twohop","private":true,"scripts":{"test":"pnpm --dir ../../native run build && pnpm --dir ../rs run build && tsc --noEmit"}}\n',
      // Direct cargo and a hop that both land in the enclosing workspace: one workspace, still bound.
      "packages/same/package.json": '{"name":"same","private":true,"scripts":{"test":"cargo test --locked && pnpm --dir ../rs run build"}}\n',
      // The second reach hides behind a same-package script: still read.
      "packages/deep/package.json": '{"name":"deep","private":true,"scripts":{"test":"pnpm run unit && pnpm run e2e","unit":"cargo test --locked","e2e":"pnpm --dir ../../native run build"}}\n',
      // Root review of f883d5ca: (A) a same-package build script that itself hops; (B) retargets whatever the script is called, and exec.
      "packages/samehop/package.json": '{"name":"samehop","private":true,"scripts":{"test":"cargo test --locked && pnpm run build","build":"pnpm --dir ../../native run build"}}\n',
      "packages/nativetest/package.json": '{"name":"nativetest","private":true,"scripts":{"test":"cargo test --locked && pnpm --dir ../../native run test"}}\n',
      "packages/filterexec/package.json": '{"name":"filterexec","private":true,"scripts":{"test":"cargo test --locked && pnpm --filter native exec cargo build"}}\n',
      "packages/yarncwd/package.json": '{"name":"yarncwd","private":true,"scripts":{"test":"cargo test --locked && yarn --cwd ../../native build"}}\n',
      // Limits are refusals, never a silent stop: ten nested scripts, and a script longer than the read limit.
      "packages/deepchain/package.json": JSON.stringify({ name: "deepchain", private: true, scripts: Object.fromEntries([["test", "pnpm run s1"], ...Array.from({ length: 10 }, (_, k) => [`s${k + 1}`, k === 9 ? "cargo test" : `pnpm run s${k + 2}`])]) }) + "\n",
      "packages/huge/package.json": JSON.stringify({ name: "huge", private: true, scripts: { test: `tsc ${"x".repeat(17000)} && cargo test` } }) + "\n",
      // Root review of 15300d82 (BLOCK3): each of these bound the enclosing workspace alone.
      // cd moves the build into native; read without the cd, `pnpm run build` looked like this package's own cargo build.
      "packages/cdhop/package.json": '{"name":"cdhop","private":true,"scripts":{"test":"cd ../../native && pnpm run build","build":"cargo build"}}\n',
      "packages/runfilter/package.json": '{"name":"runfilter","private":true,"scripts":{"test":"cargo test && pnpm run --filter native build"}}\n',
      "packages/trailingdir/package.json": '{"name":"trailingdir","private":true,"scripts":{"test":"cargo test && pnpm build --dir ../../native","build":"tsc"}}\n',
      "packages/envsecond/package.json": '{"name":"envsecond","private":true,"scripts":{"test":"pnpm run a && pnpm run b","a":"cargo test","b":"CARGO_TARGET_DIR=target pnpm run a"}}\n',
      "packages/yarnws/package.json": '{"name":"yarnws","private":true,"scripts":{"test":"cargo test && yarn workspace native run build"}}\n',
      "packages/bunrun/package.json": '{"name":"bunrun","private":true,"scripts":{"test":"cargo test && bun run --cwd ../../native build"}}\n',
      "packages/cargoc/package.json": '{"name":"cargoc","private":true,"scripts":{"test":"cargo -C ../../native build"}}\n',
      "packages/cargoconfig/package.json": '{"name":"cargoconfig","private":true,"scripts":{"test":"cargo --config build.target-dir=\\"x\\" test"}}\n',
      "packages/nodeside/package.json": '{"name":"nodeside","private":true,"scripts":{"test":"cargo test && node v.mjs"}}\n',
      "packages/rs/package.json": '{"name":"rs","private":true,"scripts":{"build":"cargo build --locked","test":"cargo test --locked"}}\n',
      "native/package.json": '{"name":"native","private":true,"scripts":{"build":"cargo build --locked","test":"cargo test --locked"}}\n',
      "native/Cargo.toml": '[workspace]\nmembers = []\n', "Cargo.toml": '[workspace]\nmembers = ["packages/rs"]\n', "packages/rs/Cargo.toml": '[package]\nname = "rs"\nversion = "0.1.0"\n',
    });
    const units = ["mix", "twohop", "same", "deep", "rs", "samehop", "nativetest", "filterexec", "yarncwd", "deepchain", "huge", "cdhop", "runfilter", "trailingdir", "envsecond", "yarnws", "bunrun", "cargoc", "cargoconfig", "nodeside"];
    const files = ["package.json", "pnpm-workspace.yaml", ...units.map((n) => `packages/${n}/package.json`), "native/package.json", "native/Cargo.toml", "Cargo.toml", "packages/rs/Cargo.toml"];
    const npmUnits = units.map((n) => ({ name: n, dir: `packages/${n}` })).concat([{ name: "native", dir: "native" }]);
    const p = planScans({ changed: files, contentRoot: dir, liveRoot: dir, trustedRoot: dir, includeTests: true, quietTests: "local", tier: "compile", cargoCommand: ["cargo"],
      rustUnits: [{ name: "rs", dir: "packages/rs", crate: "rs", cargoDir: "." }], npmUnits, npmRoots: ["."], liveExecution: true,
      targetDirs: { ".": "/checkout/target", native: "/checkout/native/target" }, platform: process.platform });
    const row = (n) => p.scans.find((s) => s.id === `test:npm:${n}`);
    const refusedFor = (n) => p.scans.find((s) => s.internal === "refuse" && new RegExp(`npm unit ${n}:`).test(s.detail))?.detail ?? null;
    for (const n of ["mix", "twohop", "deep", "samehop", "nativetest", "filterexec", "yarncwd"]) {
      assert.equal(row(n), undefined, `${n} is not planned with one workspace's target directory`);
      assert.match(refusedFor(n) ?? "", /more than one workspace \(\., native|more than one workspace \(native, \./, `${n}: ${refusedFor(n)}`);
    }
    assert.equal(row("deepchain"), undefined); assert.match(refusedFor("deepchain") ?? "", /deeper than 8 scripts/);
    assert.equal(row("huge"), undefined); assert.match(refusedFor("huge") ?? "", /longer than 16384 characters/);
    for (const [n, why] of [
      ["cdhop", /runs `cd \.\.\/\.\.\/native` \(cd\)/],
      ["runfilter", /mixed|more than one workspace \(\., native|more than one workspace \(native, \./],
      ["trailingdir", /passes arguments to packages\/trailingdir's build/],
      ["envsecond", /with its own environment/],
      ["yarnws", /yarn command \(workspace\)/],
      ["bunrun", /\(bun\), which this check cannot follow/],
      ["cargoc", /the path to cargo \(test\) redirects it/],
      ["cargoconfig", /the path to cargo \(test\) redirects it/],
      ["nodeside", /\(node\), which this check cannot follow/],
    ]) { assert.equal(row(n), undefined, `${n} is not planned`); assert.match(refusedFor(n) ?? "", why, `${n}: ${refusedFor(n)}`); }
    // A requiresBroker declaration says the test reaches cargo in a way the scripts do not show: never bound, whatever they show.
    assert.match(cargoReachOf({ unitDir: "packages/rs", scripts: { test: "cargo test" }, declared: { call: { reason: "x" } } }).unprovable, /requiresBroker/);
    assert.deepEqual(cargoReachOf({ unitDir: "packages/rs", scripts: { test: "cargo test && pnpm -s run lint", lint: "eslint ." } }), { dir: "packages/rs" }, "allowed forms still bind");
    // Root review of cbc63794 (BLOCK3 leaks): unquoted shell syntax, a second package/directory option, cargo commands outside
    // test/build/check/clippy, option clusters with C or Z, and package-manager built-ins named like scripts.
    const reach = (scripts) => cargoReachOf({ unitDir: "packages/x", scripts, readScripts: (d) => ({ native: { build: "cargo build" }, "packages/rs": { build: "cargo build" } }[d] ?? null), packageDirOf: (n) => ({ native: "native", rs: "packages/rs" }[n] ?? null) });
    for (const [scripts, why] of [
      [{ test: "cargo build --manifest\\-path=../../native/Cargo.toml" }, /unquoted "\\\\"/],
      [{ test: "cargo test *" }, /unquoted "\*"/],
      [{ test: "cargo test ~/x" }, /unquoted "~"/],
      [{ test: "echo [alias] > .cargo/config.toml && cargo test" }, /unquoted "\["/],
      [{ test: "cargo test > out.txt" }, /unquoted ">"/],
      [{ test: "cargo test ^&& %CARGO_TARGET_DIR%" }, /unquoted "\^"/],
      [{ test: "cargo test %X%" }, /unquoted "%"/],
      [{ test: "cargo test && pnpm --filter native --filter rs run build" }, /names its package or directory more than once/],
      [{ test: "cargo test && pnpm --dir ../../native --filter rs run build" }, /names its package or directory more than once/],
      [{ test: "cargo make test" }, /a cargo command \(make\) other than test, build, check, clippy/],
      [{ test: "cargo xtask dist" }, /a cargo command \(xtask\)/],
      [{ test: "cargo" }, /a cargo command \(none\)/],
      [{ test: "cargo -vC../../native build" }, /the path to cargo \(test\) redirects it/],
      [{ test: "cargo -Zunstable-options build" }, /the path to cargo \(test\) redirects it/],
      [{ test: "cargo test && npm pack", pack: "tsc" }, /npm command \(pack\)/],
    ]) assert.match(reach(scripts).unprovable ?? `bound: ${JSON.stringify(reach(scripts))}`, why, JSON.stringify(scripts));
    // Quoted, the same characters are plain text; allowed cargo forms with flags and a toolchain still bind.
    assert.deepEqual(reach({ test: "cargo +stable test --locked -q -- --test-threads \"1\" \"*glob*\"" }), { dir: "packages/x" });
    assert.deepEqual(reach({ test: "cargo clippy --locked && cargo check" }), { dir: "packages/x" });
    assert.equal(row("native")?.env.CARGO_TARGET_DIR, "/checkout/native/target", "a single reach into native is unchanged");
    assert.equal(row("same")?.env.CARGO_TARGET_DIR, "/checkout/target", `every reach in the enclosing workspace binds it (${refusedFor("same")})`);
    assert.equal(row("rs")?.env.CARGO_TARGET_DIR, "/checkout/target", "a single direct reach is unchanged");
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});
