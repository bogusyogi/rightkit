import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { COMPILER_WRAPPER_NAMES, normalizeCargoProfilesText, planRepoSync } from "./app-sync.mjs";
import { runSyncCli } from "./app-sync-command.mjs";
import { validateManifest } from "../ci/manifest.mjs";
import { renderLanes } from "../ci/sync.mjs";

const git = (cwd, ...args) => {
  const r = spawnSync("git", args, { cwd, encoding: "utf8", env: { ...process.env, GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@t", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@t" } });
  assert.equal(r.status, 0, r.stderr);
  return r.stdout.trim();
};
const lock = (...names) => `version = 4\n${names.map((n) => `\n[[package]]\nname = "${n}"\nversion = "0.1.0"\n`).join("")}`;
const pkg = (name, extra = "") => `[package]\nname = "${name}"\nversion = "0.1.0"\nedition = "2021"\n${extra}`;

// A Pulse-shaped app: a root workspace, a Tauri hub whose frontend sits above src-tauri, a QA workspace,
// a root release config, and the app's `right-release.standard.json` overrides.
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
      fingerprints: ["rustc --version", "node --version"],
      workspaces: {
        root: { extraB: ["cargo clippy --workspace --all-targets --all-features --locked --release -- -D warnings"] },
        hub: { features: ["device-link"] },
        "hub-qa-e2e": { systems: ["macos"] },
      },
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

const quiet = { out: () => {}, err: () => {} };

test("right-release sync renders a Pulse-shaped app from its standard sidecar, and a second sync is a no-op", () => {
  const repo = pulseShapedRepo();
  try {
    assert.equal(runSyncCli(["--repo", repo], quiet), 0, "sync reports no blocker");
    git(repo, "add", "-A");
    const gate = JSON.parse(fs.readFileSync(path.join(repo, "gate.json"), "utf8"));
    const ws = Object.fromEntries(gate.workspaces.map((w) => [w.id, w]));
    assert.deepEqual(Object.keys(ws).sort(), ["hub", "hub-qa-e2e", "root"]);

    // Setup outputs may sit above src-tauri (gate G2) but never leave the repository.
    for (const w of gate.workspaces) for (const s of w.setup ?? []) for (const o of s.outputs ?? []) {
      assert.ok(!path.posix.normalize(path.posix.join(w.dir, o)).split("/").includes(".."), `${w.id} output ${o} leaves the repository`);
    }
    assert.deepEqual(ws.hub.setup.map((s) => s.reads), [
      ["hub/package.json", "hub/pnpm-lock.yaml", "hub/pnpm-workspace.yaml"],
      ["hub/index.html", "hub/onboarding.html", "hub/package.json", "hub/pnpm-lock.yaml", "hub/pnpm-workspace.yaml", "hub/public", "hub/src", "hub/tsconfig.json", "hub/vite.config.ts"],
    ]);

    // Every package row's --config resolves to the real file from the folder pnpm runs in.
    assert.equal(ws.hub.package.length, 2);
    for (const step of ws.hub.package) {
      const dir = /--dir (\S+)/.exec(step.cmd)[1];
      const cfg = /--config (\S+)/.exec(step.cmd)[1];
      assert.ok(fs.existsSync(path.join(repo, ws.hub.dir, dir, cfg)), `${step.cmd}: ${cfg} does not resolve from ${dir}`);
    }

    // Overrides produce exactly these rows.
    assert.deepEqual(ws.root.b, [
      "cargo clippy --workspace --all-targets --locked --release -- -D warnings",
      "cargo clippy --workspace --all-targets --all-features --locked --release -- -D warnings",
      "cargo test --workspace --locked --release --no-run --lib --bins --tests",
      "cargo test --workspace --locked --release --doc",
    ]);
    assert.deepEqual(ws.hub.b, [
      "pnpm --dir .. exec tsc --noEmit",
      "cargo clippy --workspace --features device-link --all-targets --locked --release -- -D warnings",
      "cargo test --workspace --features device-link --locked --release --no-run --lib --bins --tests",
      "cargo test --workspace --features device-link --locked --release --doc",
    ]);
    assert.deepEqual(ws.hub.build, ["cargo build --workspace --features device-link --locked --release"]);
    assert.deepEqual(ws["hub-qa-e2e"].b, [
      "cargo clippy --workspace --all-targets --locked --release -- -D warnings",
      "cargo test --workspace --locked --release --no-run",
    ]);
    assert.equal(ws["hub-qa-e2e"].tests, undefined, "a QA workspace runs no tests row");
    assert.deepEqual(ws["hub-qa-e2e"].systems, ["macos"]);
    for (const w of gate.workspaces) assert.ok(w.reads.includes("right-release.standard.json"), `${w.id} re-keys when the overrides change`);
    assert.deepEqual(gate.fingerprints, ["rustc --version", "node --version"]);
    assert.equal(gate.checks.filter((c) => /^lock-/.test(c.id)).length, 0, "no lock-* checks");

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

test("normalizeCargoProfilesText keeps comments in [profile.release] and is idempotent", () => {
  const raw = '[package]\nname = "a"\n\n[profile.release]\n# why unwind\nlto = true\n\n[profile.dev]\nopt-level = 1\n';
  const once = normalizeCargoProfilesText(raw);
  assert.match(once, /\[profile\.release\]\npanic = "unwind"\nstrip = "symbols"\n# why unwind\n/);
  assert.doesNotMatch(once, /lto|profile\.dev/);
  assert.equal(normalizeCargoProfilesText(once), once);
});

// The overrides are written into other files: rust-toolchain.toml and the command lines of gate.json. A value that
// is not what its place takes is left out and reported, and sync never writes it.
test("an override that is not what its place takes is reported and never written; the good ones beside it are kept", () => {
  const repo = pulseShapedRepo({
    "right-release.standard.json": JSON.stringify({
      toolchain: { profile: 'minimal"\n[evil]\nx = "1', targets: ["aarch64-apple-ios", 'x"]\nevil = ["y', 7, "--help"] },
      fingerprints: ["rustc --version", 5, "node --version\nrm -rf ."],
      workspaces: {
        root: { extraB: ["cargo doc --workspace --locked --release", "", "cargo a\ncargo b", { cmd: "cargo check", run: "x" }, { cmd: "cargo check --locked --release", systems: ["linux"] }, { cmd: "cargo check", systems: ["solaris"] }, 5] },
        hub: { features: ["device-link", "serde/derive", "a b", "--config=evil", "x;rm"], systems: ["macos", "solaris"], typo: 1 },
        nope: { features: ["x"] },
        "hub-qa-e2e": "macos",
      },
    }),
  });
  try {
    const plan = planRepoSync(repo);
    const said = plan.blockers.filter((b) => b.rule === "standard-overrides");
    assert.ok(said.every((b) => b.file === "right-release.standard.json"));
    assert.deepEqual(said.map((b) => b.message).sort(), [
      'fingerprints has "node --version\\nrm -rf .", which is not a one-line command',
      "fingerprints has 5, which is not a one-line command",
      'toolchain.profile is "minimal\\"\\n[evil]\\nx = \\"1"; rustup has minimal, default, complete',
      'toolchain.targets has "--help", which is not a Rust target name',
      'toolchain.targets has "x\\"]\\nevil = [\\"y", which is not a Rust target name',
      "toolchain.targets has 7, which is not a Rust target name",
      "workspaces.hub-qa-e2e must be a table",
      'workspaces.hub.features has "--config=evil", which is not a Cargo feature name',
      'workspaces.hub.features has "a b", which is not a Cargo feature name',
      'workspaces.hub.features has "x;rm", which is not a Cargo feature name',
      'workspaces.hub.systems has "solaris", which is not one of windows, macos, linux',
      "workspaces.hub.typo is not a key sync reads (features, extraB, systems)",
      "workspaces.nope names no workspace of this repository (it has hub, hub-qa-e2e, root)",
      'workspaces.root.extraB has "", which is not a one-line command or { cmd, systems }',
      'workspaces.root.extraB has "cargo a\\ncargo b", which is not a one-line command or { cmd, systems }',
      "workspaces.root.extraB has 5, which is not a one-line command or { cmd, systems }",
      'workspaces.root.extraB has {"cmd":"cargo check","run":"x"}, which is not a one-line command or { cmd, systems }',
      'workspaces.root.extraB has {"cmd":"cargo check","systems":["solaris"]}, which is not a one-line command or { cmd, systems }',
    ].sort());

    const written = Object.fromEntries(plan.actions.map((a) => [a.file, a.content]));
    assert.equal(written["rust-toolchain.toml"], '[toolchain]\nchannel = "1.100.1"\ncomponents = ["clippy", "rustfmt"]\ntargets = ["aarch64-apple-ios"]\n');
    const everything = Object.values(written).join("\n");
    for (const bad of ["evil", "rm -rf", "x;rm", "a b", "solaris", "cargo a", "--help", '"run"']) assert.ok(!everything.includes(bad), `${bad} reached a written file`);
    const gate = JSON.parse(written["gate.json"]);
    const ws = Object.fromEntries(gate.workspaces.map((w) => [w.id, w]));
    assert.deepEqual(gate.fingerprints, ["rustc --version"]);
    assert.deepEqual(ws.hub.build, ["cargo build --workspace --features device-link,serde/derive --locked --release"]);
    assert.deepEqual(ws.hub.systems, ["macos"]);
    assert.ok(ws.root.b.includes("cargo doc --workspace --locked --release"));
    assert.ok(ws.root.b.some((s) => s?.cmd === "cargo check --locked --release" && s.systems.join() === "linux"));
    assert.equal(ws["hub-qa-e2e"].systems, undefined, "an override that is not a table changes nothing");

    assert.equal(runSyncCli(["--repo", repo], quiet), 1, "sync says so with its exit code");
    assert.equal(runSyncCli(["--check", "--repo", repo], quiet), 1);
  } finally { fs.rmSync(repo, { recursive: true, force: true }); }
});

test("a frontend whose install or build would write outside the repository gets no setup step, and sync says so", () => {
  const repo = pulseShapedRepo({ "hub/src-tauri/tauri.conf.json": JSON.stringify({ build: { frontendDist: "../../../dist" } }) });
  try {
    const plan = planRepoSync(repo);
    const said = plan.blockers.filter((b) => b.rule === "G2-setup-output");
    assert.deepEqual(said.map((b) => [b.file, b.message]), [["hub/src-tauri/tauri.conf.json", "workspace hub: the frontend setup would write ../../../dist, outside the repository; no setup step is written for it"]]);
    const gate = JSON.parse(plan.actions.find((a) => a.file === "gate.json").content);
    const hub = gate.workspaces.find((w) => w.id === "hub");
    assert.equal(hub.setup, undefined, "neither the install nor the build step is written without its output");
    assert.ok(!JSON.stringify(gate).includes("../../.."), "no path in gate.json leaves the repository");
  } finally { fs.rmSync(repo, { recursive: true, force: true }); }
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
