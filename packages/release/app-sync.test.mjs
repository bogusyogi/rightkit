import test from "node:test";
import { withoutGit } from "./test-support/fixture-git.mjs";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import * as appSync from "./app-sync.mjs";
import { applyRepoSync, COMPILER_WRAPPER_NAMES, normalizeCargoProfilesText, planRepoSync } from "./app-sync.mjs";
import { runSyncCli } from "./app-sync-command.mjs";
import { validateManifest } from "../ci/manifest.mjs";
import { renderLanes } from "../ci/sync.mjs";

const git = (cwd, ...args) => {
  if (withoutGit(cwd, args)) return "";
  const r = spawnSync("git", args, { cwd, encoding: "utf8", env: { ...process.env, GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@t", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@t" } });
  assert.equal(r.status, 0, r.stderr);
  return r.stdout.trim();
};
const lock = (...names) => `version = 4\n${names.map((n) => `\n[[package]]\nname = "${n}"\nversion = "0.1.0"\n`).join("")}`;
const pkg = (name, extra = "") => `[package]\nname = "${name}"\nversion = "0.1.0"\nedition = "2021"\n${extra}`;

// A Pulse-shaped app: a root workspace, a Tauri hub whose frontend sits above src-tauri, a QA workspace,
// a root release config, and the app's `right-release.standard.json` toolchain declaration.
function pulseShapedRepo(replace = {}) {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), "rk-app-sync-"));
  const files = {
    "Cargo.toml": '[workspace]\nmembers = ["core"]\nresolver = "2"\n\n[profile.release]\n# Keep unwinding so the crash reporter sees panics.\nlto = true\n',
    "Cargo.lock": lock("pulse-core"),
    "core/Cargo.toml": pkg("pulse-core"),
    "core/src/lib.rs": "pub fn f() {}\n",
    "right-release.config.mjs": "export default {};\n",
    "right-release.standard.json": JSON.stringify({
      toolchain: { profile: "minimal", targets: ["aarch64-apple-ios", "aarch64-apple-ios-sim"] },
    }, null, 2),
    "hub/package.json": JSON.stringify({ name: "hub", private: true, devDependencies: { typescript: "6.0.0", vite: "8.0.0" } }),
    "hub/pnpm-lock.yaml": "lockfileVersion: '9.0'\n",
    "hub/pnpm-workspace.yaml": "packages: []\n",
    "hub/tsconfig.json": "{}\n",
    "hub/vite.config.ts": "export default {};\n",
    "hub/index.html": "<!doctype html>\n",
    "hub/onboarding.html": "<!doctype html>\n",
    "hub/src/main.ts": "export {};\n",
    "hub/public/icon.svg": "<svg/>\n",
    "hub/src-tauri/Cargo.toml": `[workspace]\n\n${pkg("hub", '[features]\ndevice-link = []\n')}`,
    "hub/src-tauri/Cargo.lock": lock("hub"),
    "hub/src-tauri/src/lib.rs": "pub fn h() {}\n",
    "hub/src-tauri/tauri.conf.json": JSON.stringify({ build: { frontendDist: "../dist" } }),
    "hub/qa-e2e/Cargo.toml": `[workspace]\n\n${pkg("hub-qa-e2e")}`,
    "hub/qa-e2e/Cargo.lock": lock("hub-qa-e2e"),
    "hub/qa-e2e/src/main.rs": "fn main() {}\n",
    "hub/qa-e2e/tests/e2e.rs": "#[test]\nfn t() {}\n",
  };
  Object.assign(files, replace);
  for (const [rel, body] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(repo, rel)), { recursive: true });
    fs.writeFileSync(path.join(repo, rel), body);
  }
  git(repo, "init", "-q", "-b", "main");
  git(repo, "add", "-A");
  git(repo, "commit", "-q", "-m", "fixture");
  return repo;
}

// A repository made from `files`, synced once: the repository and the plan of that sync.
function syncedRepo(files) {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), "rk-app-sync-"));
  for (const [rel, body] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(repo, rel)), { recursive: true });
    fs.writeFileSync(path.join(repo, rel), body);
  }
  git(repo, "init", "-q", "-b", "main");
  git(repo, "add", "-A");
  git(repo, "commit", "-q", "-m", "fixture");
  const plan = planRepoSync(repo);
  applyRepoSync(plan);
  git(repo, "add", "-A");
  return { repo, plan, cleanup: () => fs.rmSync(repo, { recursive: true, force: true }) };
}

const quiet = { out: () => {}, err: () => {} };

test("right-release sync writes the toolchain pin and the K7 profile, plans no gate.json, and a second sync is a no-op", () => {
  const repo = pulseShapedRepo();
  try {
    assert.equal(runSyncCli(["--repo", repo], quiet), 0, "sync reports no blocker");
    assert.equal(fs.existsSync(path.join(repo, "gate.json")), false, "sync never writes gate.json");
    git(repo, "add", "-A");
    const toolchain = fs.readFileSync(path.join(repo, "rust-toolchain.toml"), "utf8");
    assert.match(toolchain, /^profile = "minimal"$/m);
    assert.match(toolchain, /^targets = \["aarch64-apple-ios", "aarch64-apple-ios-sim"\]$/m);
    assert.match(fs.readFileSync(path.join(repo, "Cargo.toml"), "utf8"), /# Keep unwinding so the crash reporter sees panics\./);

    const again = planRepoSync(repo);
    assert.deepEqual(again.actions.map((a) => [a.file, a.reason]), [], "a second sync writes nothing");
    assert.deepEqual(again.blockers, []);
    assert.equal(runSyncCli(["--check", "--repo", repo], quiet), 0, "sync --check after sync is clean");
  } finally { fs.rmSync(repo, { recursive: true, force: true }); }
});

test("gate.json is retired: a repo with Cargo workspaces plans no gate.json action, and an existing gate.json is reported, never written", () => {
  const repo = pulseShapedRepo();
  try {
    const plan = planRepoSync(repo);
    assert.ok(plan.info.workspaceRoots.length > 1, "the fixture has Cargo workspaces");
    assert.ok(!plan.actions.some((a) => a.file === "gate.json"));
    assert.ok(!plan.blockers.some((b) => b.file === "gate.json"));
    for (const body of ["{broken\n", '{"workspaces":[]}\n']) {
      fs.writeFileSync(path.join(repo, "gate.json"), body);
      git(repo, "add", "-A");
      const retired = planRepoSync(repo);
      assert.ok(!retired.actions.some((a) => a.file === "gate.json"));
      const rows = retired.blockers.filter((b) => b.file === "gate.json");
      assert.deepEqual(rows.map((b) => b.rule), ["GATE-retired"]);
      assert.match(rows[0].message, /gate\.json is retired/);
      assert.match(rows[0].message, /\.gate\.toml/);
      assert.equal(runSyncCli(["--repo", repo], quiet), 1);
      assert.equal(fs.readFileSync(path.join(repo, "gate.json"), "utf8"), body, "sync leaves gate.json as it found it");
    }
  } finally { fs.rmSync(repo, { recursive: true, force: true }); }
});

test("a bad toolchain profile or target in the sidecar blocks sync and never reaches rust-toolchain.toml", () => {
  const repo = pulseShapedRepo({ "right-release.standard.json": JSON.stringify({ toolchain: { profile: "everything", targets: ["aarch64-apple-ios", "not a target"] } }) });
  try {
    const plan = planRepoSync(repo);
    const messages = plan.blockers.filter((b) => b.rule === "standard-overrides").map((b) => b.message);
    assert.ok(messages.some((m) => /toolchain\.profile is "everything"/.test(m)), JSON.stringify(messages));
    assert.ok(messages.some((m) => /toolchain\.targets has "not a target"/.test(m)), JSON.stringify(messages));
    applyRepoSync(plan);
    const written = fs.readFileSync(path.join(repo, "rust-toolchain.toml"), "utf8");
    assert.match(written, /aarch64-apple-ios/, "the valid target is kept");
    assert.doesNotMatch(written, /everything|not a target/);
  } finally { fs.rmSync(repo, { recursive: true, force: true }); }
});

test("sidecar keys that only fed gate.json are retired: each is a blocker that names it, and a clean sidecar is not", () => {
  for (const key of ["workspaces", "fingerprints", "extraReads", "excludeWorkspaces", "ciWorkflow"]) {
    const repo = pulseShapedRepo({ "right-release.standard.json": JSON.stringify({ [key]: key === "ciWorkflow" ? "ci.yml" : [] }) });
    try {
      const rows = planRepoSync(repo).blockers.filter((b) => b.rule === "standard-overrides");
      assert.equal(rows.length, 1, key);
      assert.match(rows[0].message, new RegExp(`^${key} is retired`), key);
    } finally { fs.rmSync(repo, { recursive: true, force: true }); }
  }
  const clean = pulseShapedRepo({ "right-release.standard.json": JSON.stringify({ env: ["CMAKE"] }) });
  try { assert.deepEqual(planRepoSync(clean).blockers.filter((b) => b.rule === "standard-overrides"), []); }
  finally { fs.rmSync(clean, { recursive: true, force: true }); }
});

test("the retired gate.json surface is gone from the module, and the CLI refuses --no-gate-json and --include-standard-floor", () => {
  for (const name of ["renderGateJson", "preserveAppGate", "STANDARD_CHECK"]) assert.equal(name in appSync, false, name);
  const repo = pulseShapedRepo();
  try {
    for (const flag of ["--no-gate-json", "--include-standard-floor"]) {
      const out = [], err = [];
      assert.equal(runSyncCli(["--repo", repo, flag], { out: (l) => out.push(l), err: (l) => err.push(l) }), 2, flag);
      assert.match(err.join("\n"), new RegExp(`${flag} is retired: gate\\.json is retired \\(the Go gate reads \\.gate\\.toml\\)`));
      assert.deepEqual(out, []);
      assert.equal(fs.existsSync(path.join(repo, "rust-toolchain.toml")), false, "a refused invocation writes nothing");
      assert.equal(runSyncCli(["--repo", repo, `${flag}=1`], { out: () => {}, err: () => {} }), 2, `${flag}=1`);
    }
  } finally { fs.rmSync(repo, { recursive: true, force: true }); }
});

test("normalizeCargoProfilesText keeps comments in [profile.release] and is idempotent", () => {
  const raw = '[package]\nname = "a"\n\n[profile.release]\n# why unwind\nlto = true\n\n[profile.dev]\nopt-level = 1\n';
  const once = normalizeCargoProfilesText(raw);
  assert.match(once, /\[profile\.release\]\npanic = "unwind"\nstrip = "symbols"\n# why unwind\n/);
  assert.doesNotMatch(once, /lto|profile\.dev/);
  assert.equal(normalizeCargoProfilesText(once), once);
});

// ---- The pin: [rustfmt, clippy], compared without regard to the order ----
test("rust-toolchain.toml is canonical [rustfmt, clippy]; an app pinned [clippy, rustfmt] is not churned, a different pin is rewritten", () => {
  const pinned = '# the app\'s own note\n[toolchain]\nchannel = "1.100.1"\ncomponents = ["clippy", "rustfmt"]\n';
  const r = syncedRepo({
    "Cargo.toml": `[workspace]\n\n${pkg("a")}`,
    "Cargo.lock": lock("a"),
    "src/lib.rs": "",
    "rust-toolchain.toml": pinned,
    "tools/x/rust-toolchain.toml": '[toolchain]\nchannel = "nightly"\n',
  });
  try {
    const read = (rel) => fs.readFileSync(path.join(r.repo, rel), "utf8");
    assert.equal(read("rust-toolchain.toml"), pinned, "the same pin in another order is left as it is");
    assert.equal(read("tools/x/rust-toolchain.toml"), '[toolchain]\nchannel = "1.100.1"\ncomponents = ["rustfmt", "clippy"]\n');
    assert.deepEqual(planRepoSync(r.repo).actions, [], "a second sync writes nothing");
  } finally { r.cleanup(); }
});

// A workspace root with one member, for the lock refresh test.
const lockFiles = (extra = {}) => ({
  "Cargo.toml": '[workspace]\nmembers = ["a"]\nresolver = "2"\n',
  "Cargo.lock": lock("a"),
  "a/Cargo.toml": pkg("a"),
  "a/src/lib.rs": "pub fn f() {}\n",
  ...extra,
});

test("right-release refreshes an existing workspace lock after adding members without requiring a package pin", () => {
  const r = syncedRepo(lockFiles({
    "Cargo.toml": "[workspace]\nmembers = ['a', 'b']\nresolver = '2'\n",
    "b/Cargo.toml": pkg("b"),
    "b/src/lib.rs": "",
  }));
  try {
    const file = path.join(r.repo, "Cargo.lock");
    const deps = fileURLToPath(new URL("./deps.mjs", import.meta.url));
    // The refresh runs `cargo locate-project` and `cargo update` on this throwaway workspace. Neither compiles, and runCargoSync
    // sends both to plain cargo, never the build broker. The broker guard cannot tell them from a build, so these runs opt out.
    const run = (...args) => spawnSync(process.execPath, [deps, "--cargo-lock", ...args], {
      cwd: r.repo, encoding: "utf8", env: { ...process.env, CARGO_NET_OFFLINE: "true", RIGHTKIT_TEST_REAL_BROKER: "1" },
    });
    const refresh = ["--manifest", "Cargo.toml", "--refresh-workspace"];
    const original = fs.readFileSync(file, "utf8");
    assert.equal(run(...refresh, "--pin", "a=0.1.0").status, 2);
    assert.equal(run(...refresh, "--refresh-workspace").status, 2);
    const stray = path.join(r.repo, "a/Cargo.lock");
    fs.writeFileSync(stray, "stray member lock");
    const member = run("--manifest", "a/Cargo.toml", "--refresh-workspace");
    assert.equal(member.status, 1);
    assert.match(member.stderr, /RK_LOCK_UPDATE_CHECKOUT/);
    assert.equal(fs.readFileSync(stray, "utf8"), "stray member lock");
    fs.unlinkSync(stray);
    assert.equal(fs.readFileSync(file, "utf8"), original);
    const result = run(...refresh);
    assert.equal(result.status, 0, result.stderr);
    assert.match(fs.readFileSync(file, "utf8"), /name = "b"/);
    assert.equal(git(r.repo, "diff", "--name-only"), "Cargo.lock");
    fs.unlinkSync(file);
    assert.equal(run(...refresh).status, 1);
    assert.equal(fs.existsSync(file), false);
  } finally { r.cleanup(); }
});

test("the plan never runs Cargo: a Cargo on PATH that records its call is never called, and the plan is the same", () => {
  const shim = fs.mkdtempSync(path.join(os.tmpdir(), "rk-app-sync-shim-"));
  const mark = path.join(shim, "called");
  fs.writeFileSync(path.join(shim, "cargo"), `#!/bin/sh\necho called > "${mark.replace(/\\/g, "/")}"\nexit 1\n`, { mode: 0o755 });
  fs.writeFileSync(path.join(shim, "cargo.cmd"), `@echo called> "${mark}"\r\n@exit /b 1\r\n`);
  const repo = pulseShapedRepo();
  const before = process.env.PATH;
  try {
    const plain = planRepoSync(repo);
    process.env.PATH = `${shim}${path.delimiter}${before}`;
    const shimmed = planRepoSync(repo);
    assert.equal(fs.existsSync(mark), false, "sync ran Cargo");
    assert.deepEqual(shimmed.actions, plain.actions);
    assert.deepEqual(shimmed.blockers, plain.blockers);
  } finally {
    process.env.PATH = before;
    fs.rmSync(repo, { recursive: true, force: true });
    fs.rmSync(shim, { recursive: true, force: true });
  }
});

// RustRight STANDARD.md W1 and C1, held from both sides: what @rightkit/ci renders for a rust-hybrid app is what sync accepts.
function renderedRustHybrid(extra = {}) {
  const manifest = {
    schemaVersion: 1, compile: "github-actions-only", profile: "rust-hybrid", lanes: ["ci", "release-candidate"],
    matrix: { os: ["macos-15", "windows-2025"], node: ["24"] }, packageManager: "pnpm@12.29.0", templateVersion: "1.0.0",
    gate: { path: "tools/gate" }, rustCache: { workspaces: ["hub/src-tauri", "."] },
    candidate: { os: ["macos-15"], buildScript: "b", checkScript: "c", artifactRoot: "t", admissionScript: "a", stageSummaryScript: "s" },
    ...extra,
  };
  assert.deepEqual(validateManifest(manifest).errors, []);
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-app-sync-render-"));
  try {
    fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify({ name: "fixture", devDependencies: { "@rightkit/release": "0.6.52" } }));
    return Object.fromEntries(renderLanes(manifest, dir).map((file) => [`.github/workflows/${file.filename}`, file.content]));
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

for (const [label, extra] of [["", {}], [" with ciIncremental", { ciIncremental: true }]]) {
  test(`W1/C1: right-release sync passes on an app carrying the rendered rust-hybrid ci and release-candidate${label}`, () => {
    const workflows = renderedRustHybrid(extra);
    assert.deepEqual(Object.keys(workflows).sort(), [".github/workflows/ci.yml", ".github/workflows/release-candidate.yml"]);
    const repo = pulseShapedRepo(workflows);
    try {
      const lines = [];
      assert.equal(runSyncCli(["--repo", repo], { out: (l) => lines.push(l), err: (l) => lines.push(l) }), 0, lines.join("\n"));
      const plan = planRepoSync(repo);
      assert.deepEqual(plan.info.workflowFindings, []);
      assert.deepEqual(plan.blockers, []);
    } finally {
      fs.rmSync(repo, { recursive: true, force: true });
    }
  });
}

test("W1: sync refuses a workflow that names sccache or any compiler wrapper, an empty RUSTC_WRAPPER and a comment too", () => {
  const lines = [
    '          RUSTC_WRAPPER: ""', "          RUSTC_WRAPPER: sccache", "      - uses: Mozilla-Actions/sccache-action@v0",
    // The other two names RustRight's own checker reads, and a comment: it matches the file's whole text, and so does sync.
    "          RUSTC_WORKSPACE_WRAPPER: clippy-driver", '      - run: cargo build --config build.rustc-wrapper="x"', "      # no sccache here",
  ];
  for (const line of lines) {
    const repo = pulseShapedRepo({ ".github/workflows/ci.yml": `on:\n  workflow_dispatch:\njobs:\n  ci:\n    runs-on: ubuntu-24.04\n    steps:\n${line}\n` });
    try {
      assert.equal(runSyncCli(["--repo", repo], quiet), 1, line);
      assert.deepEqual(planRepoSync(repo).blockers.map((b) => [b.rule, b.file]), [["W1-sccache", ".github/workflows/ci.yml"]], line);
    } finally {
      fs.rmSync(repo, { recursive: true, force: true });
    }
  }
});

test("W1: sync reads the same four names as RustRight's own checker, in workflows and in Cargo's config", () => {
  // rustright qualification-gate/src/standard/main.go: (?i)sccache|RUSTC_WRAPPER|rustc-wrapper|RUSTC_WORKSPACE_WRAPPER
  assert.equal(COMPILER_WRAPPER_NAMES.source, "sccache|RUSTC_WRAPPER|rustc-wrapper|RUSTC_WORKSPACE_WRAPPER");
  assert.equal(COMPILER_WRAPPER_NAMES.flags, "i");
  for (const body of ['[build]\nrustc-wrapper = "x"\n', '[env]\nRUSTC_WRAPPER = "x"\n', '[env]\nRUSTC_WORKSPACE_WRAPPER = "x"\n', "# sccache\n"]) {
    const repo = pulseShapedRepo({ ".cargo/config.toml": body });
    try {
      assert.deepEqual(planRepoSync(repo).blockers.filter((b) => b.rule === "W1").map((b) => b.file), [".cargo/config.toml"], body);
    } finally {
      fs.rmSync(repo, { recursive: true, force: true });
    }
  }
});

test("sync upgrades gate scripts without changing the requested scope or turning ci-only into ci", (t) => {
  const scripts = {
    check: "rightkit-gate check --commit HEAD",
    lint: "pnpm exec rightkit-host-gate --to=check --workspace hub",
    compile: "rightkit-host-gate --to compile --commit abc --workspace hub --workspace qa",
    ci: "rightkit-host-gate --to ci",
    remote: "rightkit-host-gate --to ci-only --commit HEAD",
    rules: "rightkit-gate check --list",
    local: "rightkit-gate --to compile",
  };
  const repo = pulseShapedRepo({ "package.json": JSON.stringify({ scripts }) });
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const plan = planRepoSync(repo, { syncDoors: true });
  applyRepoSync(plan);
  assert.deepEqual(JSON.parse(fs.readFileSync(path.join(repo, "package.json"))).scripts, {
    ...scripts, check: "rightkit-gate --to preflight --commit HEAD",
    lint: "pnpm exec rightkit-gate --to preflight --workspace hub",
    compile: "rightkit-gate --to compile --commit abc --workspace hub --workspace qa",
    ci: "rightkit-gate --to ci", remote: "rightkit-gate --to ci-only --commit HEAD",
  });
  assert.deepEqual(planRepoSync(repo, { syncDoors: true }).actions, []);
});

test("sync never widens a scoped CI request or loses a custom script when migrating gate commands", (t) => {
  const scripts = {
    custom: "rightkit-host-gate --to compile && node extra.mjs",
    scoped: "rightkit-host-gate --to ci-only --workspace hub",
    foreign: "rightkit-host-gate --to package",
    unsupported: "rustright cargo test -p a",
    invalid: "rightkit-host-gate --to ci-other",
  };
  const repo = pulseShapedRepo({ "package.json": JSON.stringify({ scripts }) });
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const plan = planRepoSync(repo, { syncDoors: true });
  assert.equal(plan.actions.some((a) => a.file === "package.json"), false);
  for (const name of Object.keys(scripts)) {
    assert.ok(plan.blockers.some((b) => b.file === "package.json" && b.message.includes(name)), name);
  }
});
