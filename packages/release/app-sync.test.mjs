import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { applyRepoSync, COMPILER_WRAPPER_NAMES, discoverRepo, normalizeCargoProfilesText, planRepoSync, renderGateJson } from "./app-sync.mjs";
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

// A repository made from `files`, synced once: the repository, the plan of that sync and its parsed gate.json.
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
  const gatePath = path.join(repo, "gate.json");
  return { repo, plan, gate: fs.existsSync(gatePath) ? JSON.parse(fs.readFileSync(gatePath, "utf8")) : null, cleanup: () => fs.rmSync(repo, { recursive: true, force: true }) };
}

const quiet = { out: () => {}, err: () => {} };

// M1: every row of a Tauri workspace comes in a per-system pair that clears the bundled files the commit does not have.
const TAURI_CLEAR = '{"bundle":{"externalBin":null,"resources":null}}';
const WIN = (cmd) => `set TAURI_CONFIG=${TAURI_CLEAR}&& ${cmd}`;
const UNIX = (cmd) => `TAURI_CONFIG='${TAURI_CLEAR}' ${cmd}`;
const pair = (cmd) => [{ cmd: WIN(cmd), systems: ["windows"] }, { cmd: UNIX(cmd), systems: ["macos", "linux"] }];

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
    assert.deepEqual(gate.setup, [{ cmd: "pnpm --dir hub install --frozen-lockfile --ignore-scripts --ignore-pnpmfile", reads: ["hub/package.json", "hub/pnpm-lock.yaml", "hub/pnpm-workspace.yaml"], outputs: ["hub/node_modules"] }]);
    const typecheck = gate.checks.find((check) => check.id === "typecheck-hub");
    assert.equal(typecheck.kind, "node");
    // The standard's S1 refuses a check that reads the whole repository: the check names the frontend, and
    // right-release typecheck fails where it runs when tsc opens a repository file outside that.
    assert.deepEqual(typecheck.reads, ["hub"]);
    assert.equal(typecheck.cmd, "pnpm --dir hub exec right-release typecheck --read=hub");
    assert.equal(gate.workspaces.flatMap((workspace) => workspace.b).some((step) => /tsc --noEmit/.test(typeof step === "string" ? step : step.cmd)), false, "type checking does not repeat during compilation");
    assert.ok(gate.setup.every((step) => !step.reads.some((read) => /src|tsconfig|vite/.test(read))), "dependency setup is not invalidated by frontend source changes");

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
    // The hub is a Tauri workspace: every row is a per-system pair that clears the bundle (M1).
    assert.deepEqual(ws.hub.b, [
      ...pair("cargo clippy --workspace --features device-link --all-targets --locked --release -- -D warnings"),
      ...pair("cargo test --workspace --features device-link --locked --release --no-run --lib --bins --tests"),
      ...pair("cargo test --workspace --features device-link --locked --release --doc"),
    ]);
    assert.deepEqual(ws.hub.build, pair("cargo build --workspace --features device-link --locked --release"));
    assert.deepEqual(ws.hub.tests, pair("cargo test --workspace --features device-link --locked --release --no-fail-fast --lib --bins --tests"));
    assert.deepEqual(ws["hub-qa-e2e"].b, [
      "cargo clippy --workspace --all-targets --locked --release -- -D warnings",
      "cargo test --workspace --locked --release --no-run",
    ]);
    assert.deepEqual(ws["hub-qa-e2e"].tests, [], "a QA workspace writes an explicit empty tests row (compiled here, run against the installed app)");
    assert.deepEqual(ws["hub-qa-e2e"].systems, ["macos"]);
    for (const w of gate.workspaces) assert.ok(w.reads.includes("right-release.standard.json"), `${w.id} re-keys when the overrides change`);
    assert.deepEqual(gate.fingerprints, ["rustc --version", "node --version"]);
    assert.deepEqual(gate.checks.filter((c) => /^lock-/.test(c.id)).map((c) => c.id), gate.workspaces.map((w) => `lock-${w.id}`));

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
// is not what its place takes is reported. The proposed plan keeps valid fields,
// but gate.json is not replaced until all required declarations are resolved.
test("invalid overrides block gate regeneration while the proposed plan retains the valid declarations", () => {
  const repo = pulseShapedRepo({
    "right-release.standard.json": JSON.stringify({
      toolchain: { profile: 'minimal"\n[evil]\nx = "1', targets: ["aarch64-apple-ios", 'x"]\nevil = ["y', 7, "--help"] },
      fingerprints: ["rustc --version", 5, "node --version\nrm -rf ."],
      workspaces: {
        root: { extraB: ["cargo doc --workspace --locked --release", "", "cargo a\ncargo b", { cmd: "cargo check", run: "x" }, { cmd: "cargo check --locked --release", systems: ["linux"] }, { cmd: "cargo check", systems: ["solaris"] }, 5], onePass: "yes" },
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
      "workspaces.hub.typo is not a key sync reads (features, extraB, systems, onePass)",
      "workspaces.root.onePass must be true or false",
      "workspaces.nope names no workspace of this repository (it has hub, hub-qa-e2e, root)",
      'workspaces.root.extraB has "", which is not a one-line command or { cmd, systems }',
      'workspaces.root.extraB has "cargo a\\ncargo b", which is not a one-line command or { cmd, systems }',
      "workspaces.root.extraB has 5, which is not a one-line command or { cmd, systems }",
      'workspaces.root.extraB has {"cmd":"cargo check","run":"x"}, which is not a one-line command or { cmd, systems }',
      'workspaces.root.extraB has {"cmd":"cargo check","systems":["solaris"]}, which is not a one-line command or { cmd, systems }',
    ].sort());

    const written = Object.fromEntries(plan.actions.map((a) => [a.file, a.content]));
    assert.equal(written["rust-toolchain.toml"], '[toolchain]\nchannel = "1.100.1"\ncomponents = ["rustfmt", "clippy"]\ntargets = ["aarch64-apple-ios"]\n');
    const everything = Object.values(written).join("\n");
    for (const bad of ["evil", "rm -rf", "x;rm", "a b", "solaris", "cargo a", "--help", '"run"']) assert.ok(!everything.includes(bad), `${bad} reached a written file`);
    assert.equal(written["gate.json"], undefined, "an incomplete interpretation cannot replace the app's gate");
    const gate = renderGateJson(discoverRepo(repo)).gateJson;
    const ws = Object.fromEntries(gate.workspaces.map((w) => [w.id, w]));
    assert.deepEqual(gate.fingerprints, ["rustc --version"]);
    assert.deepEqual(ws.hub.build, [{ cmd: UNIX("cargo build --workspace --features device-link,serde/derive --locked --release"), systems: ["macos"] }]);
    assert.deepEqual(ws.hub.systems, ["macos"]);
    assert.equal(ws.root.one_pass, undefined, "an onePass that is not a boolean is not written");
    assert.ok(ws.root.b[0].startsWith("cargo clippy "), "and the clippy row stays");
    assert.ok(ws.root.b.includes("cargo doc --workspace --locked --release"));
    assert.ok(ws.root.b.some((s) => s?.cmd === "cargo check --locked --release" && s.systems.join() === "linux"));
    assert.equal(ws["hub-qa-e2e"].systems, undefined, "an override that is not a table changes nothing");

    assert.equal(runSyncCli(["--repo", repo], quiet), 1, "sync says so with its exit code");
    assert.equal(runSyncCli(["--check", "--repo", repo], quiet), 1);
  } finally { fs.rmSync(repo, { recursive: true, force: true }); }
});

test("a frontend whose install or build would write outside the repository blocks gate regeneration", () => {
  const repo = pulseShapedRepo({ "hub/src-tauri/tauri.conf.json": JSON.stringify({ build: { frontendDist: "../../../dist" } }) });
  try {
    const plan = planRepoSync(repo);
    const said = plan.blockers.filter((b) => b.rule === "G2-setup-output");
    assert.deepEqual(said.map((b) => [b.file, b.message]), [["hub/src-tauri/tauri.conf.json", "workspace hub: the frontend setup would write ../../../dist, outside the repository; no setup step is written for it"]]);
    assert.equal(plan.actions.find((a) => a.file === "gate.json"), undefined, "no incomplete gate replaces the application's required setup");
  } finally { fs.rmSync(repo, { recursive: true, force: true }); }
});

// ---- Tauri sidecar app (M1, M2): bundles a sidecar and resources the commit does not have ----
function tauriSidecarFiles(extra = {}) {
  return {
    "package.json": JSON.stringify({ name: "web", private: true, devDependencies: { vite: "8.0.0" } }),
    "pnpm-lock.yaml": "lockfileVersion: '9.0'\n",
    "index.html": "<!doctype html>\n",
    "src/main.ts": "export {};\n",
    "right-release.config.json": "{}\n",
    "legal/notice.txt": "notice\n",
    "docs-data/y.txt": "y\n",
    "kit/shared/Cargo.toml": pkg("shared"),
    "kit/shared/src/lib.rs": "pub fn s() {}\n",
    "src-tauri/Cargo.toml": `[workspace]\n\n${pkg("desk", '\n[dependencies]\nshared = { path = "../kit/shared" }\n\n[build-dependencies]\ntauri-build = "2"\n')}`,
    "src-tauri/Cargo.lock": lock("desk", "shared"),
    "src-tauri/src/lib.rs": 'pub const Y: &str = include_str!("../../docs-data/y.txt");\npub const Z: &[u8] = include_bytes!("data/z.bin");\n',
    "src-tauri/src/data/z.bin": "z",
    "src-tauri/build.rs": 'const WATCH: &str = "gen/conf.json";\nfn main() {\n    println!("cargo:rerun-if-changed={WATCH}");\n    println!("cargo:rerun-if-changed=../legal");\n    println!("cargo:rerun-if-changed=../kit/shared");\n}\n',
    "src-tauri/gen/conf.json": "{}\n",
    "src-tauri/tauri.conf.json": JSON.stringify({ build: { frontendDist: "../dist" }, bundle: { externalBin: ["binaries/side"], resources: ["../legal/*"] } }),
    ...extra,
  };
}

test("M1: a Tauri workspace bundling a sidecar the commit lacks clears it in every b, build and tests row, per system, and stages it in package before packaging", () => {
  const r = syncedRepo(tauriSidecarFiles());
  try {
    const ws = r.gate.workspaces.find((w) => w.id === "src-tauri");
    assert.ok(ws, "workspace rendered");
    const cmd = (sub, rest) => `cargo ${sub} --workspace ${rest}`;
    assert.deepEqual(ws.b, [
      ...pair(cmd("clippy", "--all-targets --locked --release -- -D warnings")),
      ...pair(cmd("test", "--locked --release --no-run --lib --bins --tests")),
      ...pair(cmd("test", "--locked --release --doc")),
    ]);
    assert.deepEqual(ws.build, pair(cmd("build", "--locked --release")));
    assert.deepEqual(ws.tests, pair(cmd("test", "--locked --release --no-fail-fast --lib --bins --tests")));
    for (const stage of [ws.b, ws.build, ws.tests]) for (const step of stage) assert.ok(step.cmd.includes("TAURI_CONFIG"), step.cmd);
    assert.equal(ws.b.some((s) => /stage-sidecar/.test(s.cmd)), false, "staging is not in b");

    assert.deepEqual(ws.package.map((s) => [s.cmd.replace(/^pnpm --dir \.\. exec right-release /, ""), s.systems]), [
      ["stage-sidecar --config right-release.config.json --target x86_64-pc-windows-msvc", ["windows"]],
      ["stage-sidecar --config right-release.config.json --target aarch64-apple-darwin", ["macos"]],
      ["package --config right-release.config.json --platform win", ["windows"]],
      ["package --config right-release.config.json --platform mac", ["macos"]],
    ]);
    // S7: no plain command runs in two stages.
    const plain = [...ws.b, ...ws.build, ...ws.tests].map((s) => s.cmd);
    assert.equal(new Set(plain).size, plain.length);

    // The frontend is a setup step's output, above src-tauri.
    assert.deepEqual(ws.setup.map((s) => s.outputs), [["../node_modules"], ["../dist"]]);

    // M2: includes, watched paths (a {CONST} too), crates reached by path, committed resources, the release config.
    for (const want of ["docs-data/y.txt", "legal", "kit/shared", "src-tauri", "right-release.config.json", "rust-toolchain.toml"]) {
      assert.ok(ws.reads.includes(want), `reads names ${want}: ${ws.reads.join(", ")}`);
    }
    assert.equal(ws.reads.includes("dist"), false);
    assert.ok(!ws.reads.some((p) => p.startsWith("src-tauri/")), "children collapse under src-tauri");
    assert.deepEqual(r.plan.blockers, []);
    assert.deepEqual(planRepoSync(r.repo).actions, [], "a second sync writes nothing");
  } finally { r.cleanup(); }
});

test("M1: a bundled sidecar the commit has still clears the bundle in every row, needs no stage-sidecar, and the committed resource is read", () => {
  const r = syncedRepo(tauriSidecarFiles({ "src-tauri/binaries/side": "bin" }));
  try {
    const ws = r.gate.workspaces.find((w) => w.id === "src-tauri");
    for (const stage of [ws.b, ws.build, ws.tests]) for (const step of stage) assert.ok(typeof step === "object" && step.cmd.includes("TAURI_CONFIG"), JSON.stringify(step));
    assert.deepEqual(ws.package.map((s) => s.cmd.replace(/^pnpm --dir \.\. exec right-release /, "")), [
      "package --config right-release.config.json --platform win",
      "package --config right-release.config.json --platform mac",
    ]);
    assert.ok(ws.reads.includes("legal"));
    assert.ok(ws.reads.includes("src-tauri"));
  } finally { r.cleanup(); }
});

test("M1: a workspace limited to one system gets only that system's clearing row", () => {
  const r = syncedRepo(tauriSidecarFiles({ "right-release.standard.json": JSON.stringify({ workspaces: { "src-tauri": { systems: ["macos"] } } }) }));
  try {
    const ws = r.gate.workspaces.find((w) => w.id === "src-tauri");
    assert.deepEqual(ws.systems, ["macos"]);
    assert.equal(ws.build.length, 1);
    assert.deepEqual(ws.build[0].systems, ["macos"]);
    assert.ok(ws.build[0].cmd.startsWith("TAURI_CONFIG='"));
  } finally { r.cleanup(); }
});

// A HeardRight-shaped app: the Cargo root sits above src-tauri, the sidecar is not committed and the release config is in the app folder.
test("a Tauri app whose workspace root is above src-tauri gets per-system TAURI_CONFIG rows, stage-sidecar in package and an empty tests row on its QA workspace", () => {
  const r = syncedRepo({
    "app/Cargo.toml": '[workspace]\nmembers = ["src-tauri"]\nresolver = "2"\n',
    "app/Cargo.lock": lock("hr"),
    "app/src-tauri/Cargo.toml": pkg("hr", '\n[build-dependencies]\ntauri-build = "2"\n'),
    "app/src-tauri/src/lib.rs": "pub fn f() {}\n",
    "app/src-tauri/tauri.conf.json": JSON.stringify({ build: { frontendDist: "../dist" }, bundle: { externalBin: ["binaries/engine"] } }),
    "app/package.json": JSON.stringify({ name: "app", private: true, devDependencies: { vite: "8.0.0" } }),
    "app/pnpm-lock.yaml": "lockfileVersion: '9.0'\n",
    "app/index.html": "<!doctype html>\n",
    "app/src/main.ts": "export {};\n",
    "app/right-release.config.mjs": "export default {};\n",
    "app/qa-e2e/Cargo.toml": `[workspace]\n\n${pkg("hr-qa")}`,
    "app/qa-e2e/Cargo.lock": lock("hr-qa"),
    "app/qa-e2e/src/main.rs": "fn main() {}\n",
    "app/qa-e2e/tests/e2e.rs": "#[test]\nfn t() {}\n",
  });
  try {
    const ws = Object.fromEntries(r.gate.workspaces.map((w) => [w.id, w]));
    assert.deepEqual(Object.keys(ws).sort(), ["app", "app-qa-e2e"]);
    assert.deepEqual(ws.app.b, [
      ...pair("cargo clippy --workspace --all-targets --locked --release -- -D warnings"),
      ...pair("cargo test --workspace --locked --release --no-run --lib --bins --tests"),
      ...pair("cargo test --workspace --locked --release --doc"),
    ]);
    assert.deepEqual(ws.app.package.map((s) => [s.cmd, s.systems]), [
      ["pnpm exec right-release stage-sidecar --config right-release.config.mjs --target x86_64-pc-windows-msvc", ["windows"]],
      ["pnpm exec right-release stage-sidecar --config right-release.config.mjs --target aarch64-apple-darwin", ["macos"]],
      ["pnpm exec right-release package --config right-release.config.mjs --platform win", ["windows"]],
      ["pnpm exec right-release package --config right-release.config.mjs --platform mac", ["macos"]],
    ]);
    assert.deepEqual(ws.app.setup.map((s) => s.outputs), [["node_modules"], ["dist"]]);
    assert.deepEqual(ws["app-qa-e2e"].b, ["cargo clippy --workspace --all-targets --locked --release -- -D warnings", "cargo test --workspace --locked --release --no-run"]);
    assert.deepEqual(ws["app-qa-e2e"].tests, []);
    assert.deepEqual(r.plan.blockers, []);
  } finally { r.cleanup(); }
});

// ---- QA harness workspaces: compiled here, run against the installed app elsewhere ----
test("-e2e, qa-steps and qa/steps harnesses lint and compile their tests here and write an explicit empty tests row", () => {
  const harnesses = (dirs) => {
    const files = {};
    for (const dir of [...dirs, "plain"]) {
      const name = dir.replace(/\W/g, "-");
      files[`${dir}/Cargo.toml`] = `[workspace]\n\n${pkg(name)}`;
      files[`${dir}/Cargo.lock`] = lock(name);
      files[`${dir}/src/main.rs`] = "fn main() {}\n";
    }
    return syncedRepo(files);
  };
  for (const dirs of [["native-e2e", "qa/steps", "apps/web-e2e"], ["qa-steps"]]) {
    const r = harnesses(dirs);
    try {
      const qa = r.gate.workspaces.filter((x) => x.id !== "plain");
      assert.equal(qa.length, dirs.length, dirs.join(","));
      for (const w of qa) {
        assert.deepEqual(w.b, ["cargo clippy --workspace --all-targets --locked --release -- -D warnings", "cargo test --workspace --locked --release --no-run"], w.dir);
        assert.deepEqual(w.tests, [], w.dir);
      }
      assert.equal(r.gate.workspaces.find((x) => x.id === "plain").tests.length, 1, "an ordinary workspace still runs its tests");
    } finally { r.cleanup(); }
  }
});

// ---- A root package: sources, build script and includes are read; no library means no --lib ----
test("a root package with no library reads its manifest, sources and build script, and its rows carry no --lib", () => {
  const r = syncedRepo({
    "Cargo.toml": pkg("app"),
    "Cargo.lock": lock("app"),
    "build.rs": 'fn main() {\n    println!("cargo:rerun-if-changed=assets/schema.json");\n}\n',
    "assets/schema.json": "{}\n",
    "src/main.rs": 'const S: &str = include_str!("../assets/schema.json");\nfn main() { let _ = S; }\n',
    "tests/it.rs": "",
  });
  try {
    const ws = r.gate.workspaces[0];
    for (const want of ["Cargo.toml", "Cargo.lock", "src", "build.rs", "tests", "assets/schema.json"]) assert.ok(ws.reads.includes(want), `${want} in ${ws.reads.join(", ")}`);
    assert.deepEqual(ws.b, [
      "cargo clippy --workspace --all-targets --locked --release -- -D warnings",
      "cargo test --workspace --locked --release --no-run --bins --tests",
    ]);
    assert.deepEqual(ws.tests, ["cargo test --workspace --locked --release --no-fail-fast --bins --tests"]);
  } finally { r.cleanup(); }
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

// ---- one_pass: the clippy row goes, and the compile row keeps what clippy --all-targets covered ----
const onePassFiles = (extra = {}, overrides = { root: { onePass: true } }) => ({
  "Cargo.toml": '[workspace]\nmembers = ["a"]\nresolver = "2"\n',
  "Cargo.lock": lock("a"),
  "a/Cargo.toml": pkg("a"),
  "a/src/lib.rs": "pub fn f() {}\n",
  "right-release.standard.json": JSON.stringify({ workspaces: overrides }),
  ...extra,
});

test("onePass writes one_pass and drops the clippy row; with example or bench targets the compile row is --all-targets, without them --lib --bins --tests", () => {
  const plain = syncedRepo(onePassFiles());
  try {
    const ws = plain.gate.workspaces[0];
    assert.equal(ws.one_pass, true);
    assert.deepEqual(ws.b, [
      "cargo test --workspace --locked --release --no-run --lib --bins --tests",
      "cargo test --workspace --locked --release --doc",
    ], "no clippy row beside one_pass");
    assert.deepEqual(plain.plan.blockers, []);
    assert.deepEqual(planRepoSync(plain.repo).actions, [], "a second sync writes nothing");
  } finally { plain.cleanup(); }
  for (const extra of [{ "a/examples/demo.rs": "fn main() {}\n" }, { "a/benches/speed.rs": "fn main() {}\n" }]) {
    const r = syncedRepo(onePassFiles(extra));
    try {
      assert.equal(r.gate.workspaces[0].one_pass, true);
      assert.deepEqual(r.gate.workspaces[0].b, [
        "cargo test --workspace --locked --release --no-run --all-targets",
        "cargo test --workspace --locked --release --doc",
      ], Object.keys(extra)[0]);
    } finally { r.cleanup(); }
  }
  // Without onePass the same example is compiled and linted by the clippy row, so the compile row is unchanged.
  const off = syncedRepo(onePassFiles({ "a/examples/demo.rs": "fn main() {}\n" }, { root: { onePass: false } }));
  try {
    assert.equal(off.gate.workspaces[0].one_pass, undefined);
    assert.deepEqual(off.gate.workspaces[0].b.slice(0, 2), [
      "cargo clippy --workspace --all-targets --locked --release -- -D warnings",
      "cargo test --workspace --locked --release --no-run --lib --bins --tests",
    ]);
  } finally { off.cleanup(); }
});

test("onePass with an extraB clippy row is a blocker: the same crates would be linted twice", () => {
  const r = syncedRepo(onePassFiles({}, { root: { onePass: true, extraB: ["cargo clippy --workspace --all-targets --locked --release -- -D warnings"] } }));
  try {
    assert.deepEqual(r.plan.blockers.map((b) => [b.rule, b.file]), [["S7-one-pass", "right-release.standard.json"]]);
  } finally { r.cleanup(); }
});

// ---- Required checks stay; the lock row that checked nothing is gone ----
test("an app's own checks survive a sync (a pnpm install command and a core-tests id too); only sync's own fmt and lock rows go", () => {
  const own = [
    { id: "desktop-lint", cmd: "pnpm install --frozen-lockfile && pnpm lint", dir: ".", reads: ["package.json"] },
    { id: "desktop-web", cmd: "pnpm typecheck && pnpm test && pnpm audit --prod", dir: ".", reads: ["package.json"] },
    { id: "core-tests", cmd: "node --test core", dir: ".", reads: ["core"] },
    { id: "ui-format", cmd: "pnpm prettier --check .", dir: ".", reads: ["package.json"] },
  ];
  const syncOwn = [
    { id: "fmt-root", dir: ".", reads: ["Cargo.toml"], cmd: "cargo fmt --all -- --check" },
    { id: "lock-root", dir: ".", reads: ["Cargo.lock", "Cargo.toml"], cmd: "cargo metadata --locked --offline --no-deps" },
    { id: "a-format", dir: ".", reads: ["Cargo.toml"], cmd: "cargo fmt --all -- --check" },
  ];
  const r = syncedRepo(onePassFiles({ "gate.json": JSON.stringify({ checks: [...syncOwn, ...own] }) }));
  try {
    assert.deepEqual(r.gate.checks.map((c) => c.id), ["standard", "fmt-root", "lock-root", ...own.map((c) => c.id)], "the standard check, sync's fmt and lock rows, then every app check, in order");
    assert.deepEqual(r.gate.checks.slice(3), own, "an app check is kept as the app wrote it");
    assert.deepEqual(planRepoSync(r.repo).actions, [], "a second sync writes nothing");
  } finally { r.cleanup(); }
});

test("lock inputs include non-default members and a path crate's inherited root manifest", () => {
  const r = syncedRepo(onePassFiles({
    "Cargo.toml": "[workspace]\ndefault-members = ['a']\nmembers = ['a', 'b']\n[workspace.dependencies]\nb = { path = 'b' }\n[workspace.package]\nversion = '0.1.0'\n",
    "a/Cargo.toml": "[package]\nname = 'a'\nversion.workspace = true\n[dependencies]\nb.workspace = true\n",
    "b/Cargo.toml": pkg("b"),
    "b/src/lib.rs": "",
    "app/Cargo.toml": pkg("app", "[workspace]\n[dependencies]\na = { path = '../a' }\n"),
    "app/src/lib.rs": "",
    "app/Cargo.lock": lock("app", "a"),
  }));
  try {
    const reads = (id) => r.gate.checks.find((c) => c.id === id).reads;
    assert.ok(reads("lock-root").includes("b/Cargo.toml"));
    assert.ok(reads("lock-app").includes("Cargo.toml"));
    assert.ok(reads("lock-app").includes("a/Cargo.toml"));
    assert.ok(reads("lock-app").includes("b/Cargo.toml"));
  } finally { r.cleanup(); }
});

test("lock inputs cover glob additions, transitive path dependencies and Cargo configuration", () => {
  const r = syncedRepo(onePassFiles({
    "Cargo.toml": "[workspace]\nmembers = ['a', 'members/*']\nresolver = '2'\n",
    "a/Cargo.toml": pkg("a", "[dependencies]\nb = {path = '../b'}\n"),
    "b/Cargo.toml": pkg("b"),
    "b/src/lib.rs": "",
    "members/c/Cargo.toml": pkg("c"),
    "members/c/src/lib.rs": "",
    ".cargo/config.toml": "[net]\noffline = true\n",
  }));
  try {
    assert.deepEqual(r.gate.checks.find((c) => c.id === "lock-root").reads,
      [".cargo/config.toml", "Cargo.lock", "Cargo.toml", "a/Cargo.toml", "b/Cargo.toml", "members", "rust-toolchain.toml"]);
  } finally { r.cleanup(); }
});

test("right-release refreshes an existing workspace lock after adding members without requiring a package pin", () => {
  const r = syncedRepo(onePassFiles({
    "Cargo.toml": "[workspace]\nmembers = ['a', 'b']\nresolver = '2'\n",
    "b/Cargo.toml": pkg("b"),
    "b/src/lib.rs": "",
  }));
  try {
    const file = path.join(r.repo, "Cargo.lock");
    const deps = fileURLToPath(new URL("./deps.mjs", import.meta.url));
    const run = (...args) => spawnSync(process.execPath, [deps, "--cargo-lock", ...args], {
      cwd: r.repo, encoding: "utf8", env: { ...process.env, CARGO_NET_OFFLINE: "true" },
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
    const check = r.gate.checks.find((c) => c.id === "lock-root");
    const [cmd, ...args] = check.cmd.split(" ");
    const verified = spawnSync(cmd, args, { cwd: r.repo, encoding: "utf8" });
    assert.equal(verified.status, 0, verified.stderr);
    assert.equal(fs.existsSync(path.join(r.repo, "target")), false);
    fs.unlinkSync(file);
    assert.equal(run(...refresh).status, 1);
    assert.equal(fs.existsSync(file), false);
  } finally { r.cleanup(); }
});

test("a lock check resolves member and path dependencies and rejects stale or missing locks without writing", () => {
  const r = syncedRepo(onePassFiles());
  try {
    const check = r.gate.checks.find((c) => c.id === "lock-root");
    assert.deepEqual(check.reads, ["Cargo.lock", "Cargo.toml", "a/Cargo.toml", "rust-toolchain.toml"]);
    const [cmd, ...args] = check.cmd.split(" ");
    const run = () => spawnSync(cmd, args, { cwd: path.join(r.repo, check.dir), encoding: "utf8" });
    const valid = run();
    assert.equal(valid.status, 0, valid.error?.message ?? valid.stderr);
    const file = path.join(r.repo, "Cargo.lock");
    const original = fs.readFileSync(file, "utf8");
    fs.writeFileSync(path.join(r.repo, "a/Cargo.toml"), pkg("a").replace("0.1.0", "0.2.0"));
    const stale = run();
    assert.equal(stale.status, 101, stale.stderr);
    assert.match(stale.stderr, /--locked/);
    assert.equal(fs.readFileSync(file, "utf8"), original);
    fs.unlinkSync(file);
    assert.equal(run().status, 101);
    assert.equal(fs.existsSync(file), false);
    git(r.repo, "add", "-A");
    const plan = planRepoSync(r.repo);
    assert.ok(plan.blockers.some((b) => b.rule === "R1-lock-missing"));
    assert.ok(!plan.actions.some((a) => a.file === "gate.json"));
    const ws = r.gate.workspaces[0];
    for (const row of [...ws.b, ...ws.build, ...ws.tests]) if (/\bcargo (?:build|test|clippy)\b/.test(row)) assert.match(row, / --locked /, row);
  } finally { r.cleanup(); }
});

// ---- The shipped feature set on a Tauri desktop build ----
test("a Tauri workspace builds the shipped shape: every cargo row carries tauri/custom-protocol, before the app's own features; other workspaces and extraB rows do not", () => {
  const hubToml = `[workspace]\n\n${pkg("hub", '[features]\ndevice-link = []\n\n[dependencies]\ntauri = "2"\n')}`;
  const repo = pulseShapedRepo({ "hub/src-tauri/Cargo.toml": hubToml });
  try {
    assert.equal(runSyncCli(["--repo", repo], quiet), 0, "sync reports no blocker");
    const gate = JSON.parse(fs.readFileSync(path.join(repo, "gate.json"), "utf8"));
    const ws = Object.fromEntries(gate.workspaces.map((w) => [w.id, w]));
    const f = "--features tauri/custom-protocol,device-link";
    assert.deepEqual(ws.hub.b, [
      ...pair(`cargo clippy --workspace ${f} --all-targets --locked --release -- -D warnings`),
      ...pair(`cargo test --workspace ${f} --locked --release --no-run --lib --bins --tests`),
      ...pair(`cargo test --workspace ${f} --locked --release --doc`),
    ]);
    assert.deepEqual(ws.hub.build, pair(`cargo build --workspace ${f} --locked --release`));
    assert.deepEqual(ws.hub.tests, pair(`cargo test --workspace ${f} --locked --release --no-fail-fast --lib --bins --tests`));
    for (const id of ["root", "hub-qa-e2e"]) {
      for (const step of [...ws[id].b, ...ws[id].build, ...ws[id].tests]) assert.ok(!/custom-protocol/.test(typeof step === "string" ? step : step.cmd), `${id}: ${JSON.stringify(step)}`);
    }
    assert.deepEqual(planRepoSync(repo).actions, [], "a second sync writes nothing");
  } finally { fs.rmSync(repo, { recursive: true, force: true }); }

  // With no feature of its own the row carries the one; a `tauri` that only a target table names counts; a row the app wrote is its own.
  const targetToml = `[workspace]\n\n${pkg("desk", "\n[target.'cfg(windows)'.dependencies]\ntauri = \"2\"\n")}`;
  const r = syncedRepo(tauriSidecarFiles({
    "src-tauri/Cargo.toml": targetToml,
    "right-release.standard.json": JSON.stringify({ workspaces: { "src-tauri": { extraB: ["cargo check --workspace --locked --release"] } } }),
  }));
  try {
    const ws = r.gate.workspaces.find((w) => w.id === "src-tauri");
    assert.deepEqual(ws.build, pair("cargo build --workspace --features tauri/custom-protocol --locked --release"));
    assert.ok(ws.b.some((s) => s.cmd.endsWith("cargo check --workspace --locked --release")), "the app's own row is as it wrote it");
    assert.ok(ws.b.filter((s) => /cargo (?:clippy|test)/.test(s.cmd)).every((s) => s.cmd.includes("--features tauri/custom-protocol ")), "every generated cargo row carries it");
  } finally { r.cleanup(); }
});

// ---- Sidecars a release config stages, and example / bench tables ----
const sidecarDestFiles = (cfgFile, cfgBody, extra = {}) => ({
  "package.json": JSON.stringify({ name: "web", private: true, devDependencies: { vite: "8.0.0" } }),
  "pnpm-lock.yaml": "lockfileVersion: '9.0'\n",
  "index.html": "<!doctype html>\n",
  "src/main.ts": "export {};\n",
  [cfgFile]: cfgBody,
  "src-tauri/Cargo.toml": `[workspace]\n\n${pkg("desk", '\n[build-dependencies]\ntauri-build = "2"\n')}`,
  "src-tauri/Cargo.lock": lock("desk"),
  "src-tauri/src/lib.rs": "pub fn f() {}\n",
  // The bundled folder is committed; the sidecar the release config stages into it is not.
  "src-tauri/binaries/README.md": "sidecars are staged here\n",
  "src-tauri/tauri.conf.json": JSON.stringify({ build: { frontendDist: "../dist" }, bundle: { resources: ["binaries/*"] } }),
  ...extra,
});

test("a sidecar dest the release config stages into a bundled folder the commit lacks gets stage-sidecar rows in package, from a JSON config and from a legacy module", () => {
  const staged = (cfg) => [
    [`stage-sidecar --config ${cfg} --target x86_64-pc-windows-msvc`, ["windows"]],
    [`stage-sidecar --config ${cfg} --target aarch64-apple-darwin`, ["macos"]],
    [`package --config ${cfg} --platform win`, ["windows"]],
    [`package --config ${cfg} --platform mac`, ["macos"]],
  ];
  const rows = (r) => r.gate.workspaces.find((w) => w.id === "src-tauri").package.map((s) => [s.cmd.replace(/^pnpm --dir \.\. exec right-release /, ""), s.systems]);
  const json = JSON.stringify({ sidecars: [{ kind: "cargo-bin", name: "engine", dest: "src-tauri/binaries/engine" }] });
  const mjs = "export default {\n  sidecars: [\n    { kind: 'cargo-bin', name: 'engine', dest: 'src-tauri/binaries/engine', platforms: ['win'] },\n  ],\n};\n";
  for (const [file, body] of [["right-release.config.json", json], ["right-release.config.mjs", mjs]]) {
    const r = syncedRepo(sidecarDestFiles(file, body));
    try {
      assert.deepEqual(rows(r), staged(file), file);
      assert.deepEqual(r.plan.blockers, [], file);
    } finally { r.cleanup(); }
  }
  // A dest the commit has, and a dest outside every bundled folder, need no staging.
  const has = syncedRepo(sidecarDestFiles("right-release.config.json", json, { "src-tauri/binaries/engine": "bin" }));
  const outside = syncedRepo(sidecarDestFiles("right-release.config.json", JSON.stringify({ sidecars: [{ kind: "cargo-bin", name: "engine", dest: "dist/stage/engine" }] })));
  try {
    for (const r of [has, outside]) assert.deepEqual(rows(r).map(([c]) => c.split(" ")[0]), ["package", "package"]);
  } finally { has.cleanup(); outside.cleanup(); }
});

test("[[example]] and [[bench]] tables count as extra targets with no examples/ or benches/ folder: onePass compiles --all-targets", () => {
  for (const table of ['[[example]]\nname = "demo"\npath = "tools/demo.rs"\n', '[[bench]]\nname = "speed"\nharness = false\npath = "tools/speed.rs"\n']) {
    const r = syncedRepo(onePassFiles({ "a/Cargo.toml": pkg("a", `\n${table}`), "a/tools/demo.rs": "fn main() {}\n", "a/tools/speed.rs": "fn main() {}\n" }));
    try {
      assert.deepEqual(r.gate.workspaces[0].b, [
        "cargo test --workspace --locked --release --no-run --all-targets",
        "cargo test --workspace --locked --release --doc",
      ], table);
    } finally { r.cleanup(); }
  }
});

// ---- outputs: no consumer reads them, so the key is not part of the schema ----
test("outputs is not a key sync reads: it is reported, and nothing of it reaches gate.json", () => {
  const r = syncedRepo(onePassFiles({
    "right-release.standard.json": JSON.stringify({ workspaces: { root: { outputs: { build: ["release/a-bin"] } } } }),
  }));
  try {
    assert.deepEqual(r.plan.blockers.map((b) => [b.rule, b.message]), [["standard-overrides", "workspaces.root.outputs is not a key sync reads (features, extraB, systems, onePass)"]]);
    const written = JSON.stringify(r.gate);
    assert.ok(!written.includes("release/a-bin") && !written.includes('"outputs":[') , "no output reached gate.json");
    assert.deepEqual(r.gate.workspaces[0].build, ["cargo build --workspace --locked --release"]);
  } finally { r.cleanup(); }
});

// ---- A copy of each real app's gate.json ----
// The gate.json each of the three apps commits (HeardRight 557d24cd, Pulse c4ef4633d, CodeRight be1eb237f), copied into
// fixtures/app-gates. The app's source is not here, so a repository is built around each: the same workspaces in the same
// folders, with the library, binary, doctest, TypeScript, sidecar and Tauri facts the gate.json's own rows show, and the
// app's standard overrides read back from them (features, one_pass, systems, env). That repository is synced over the
// copy, so what the generator writes is compared with what the app commits.
// BEGIN appFromGate
const APP_GATES = path.join(path.dirname(fileURLToPath(import.meta.url)), "fixtures", "app-gates");
const rowCmd = (step) => (typeof step === "string" ? step : step.cmd);

function appFromGate(gate) {
  const files = { "gate.json": `${JSON.stringify(gate, null, 2)}\n` };
  const workspaces = {};
  for (const ws of gate.workspaces) {
    const cmds = [...ws.b, ...ws.build, ...ws.tests].map(rowCmd);
    const hasLib = cmds.some((c) => /--lib\b/.test(c));
    const hasDoc = cmds.some((c) => /--doc\b/.test(c));
    const hasTs = cmds.some((c) => /tsc --noEmit/.test(c));
    const tauri = ws.setup !== undefined || ws.package !== undefined;
    const staged = (ws.package ?? []).some((s) => /stage-sidecar/.test(rowCmd(s)));
    const at = (dir, rel) => (dir === "." ? rel : `${dir}/${rel}`);
    // A Tauri crate sits in src-tauri: the workspace folder itself, or one below it where the Cargo root is above.
    const crate = !tauri ? ws.dir : ws.dir.endsWith("src-tauri") ? ws.dir : `${ws.dir}/src-tauri`;
    const front = tauri ? path.posix.dirname(crate) : null;
    const lib = `${hasLib ? "\n[lib]\n" : ""}${hasLib && !hasDoc ? "doctest = false\n" : ""}`;
    const deps = tauri ? '\n[dependencies]\ntauri = "2"\n\n[build-dependencies]\ntauri-build = "2"\n' : "";
    if (crate === ws.dir) {
      files[at(crate, "Cargo.toml")] = `[workspace]\n\n${pkg(ws.id, `${lib}${deps}`)}`;
    } else {
      files[at(ws.dir, "Cargo.toml")] = '[workspace]\nmembers = ["src-tauri"]\nresolver = "2"\n';
      files[at(crate, "Cargo.toml")] = pkg(ws.id, `${lib}${deps}`);
    }
    files[at(ws.dir, "Cargo.lock")] = lock(ws.id);
    files[at(crate, hasLib ? "src/lib.rs" : "src/main.rs")] = hasLib ? "pub fn f() {}\n" : "fn main() {}\n";
    if (tauri) {
      files[at(crate, "tauri.conf.json")] = JSON.stringify({ build: { frontendDist: "../dist" }, bundle: staged ? { externalBin: ["binaries/side"] } : {} });
      files[at(front, "package.json")] = JSON.stringify({ name: "web", private: true, devDependencies: { vite: "8.0.0", ...(hasTs ? { typescript: "6.0.0" } : {}) } });
      files[at(front, "pnpm-lock.yaml")] = "lockfileVersion: '9.0'\n";
      files[at(front, "index.html")] = "<!doctype html>\n";
      files[at(front, "src/main.ts")] = "export {};\n";
      if (hasTs) files[at(front, "tsconfig.json")] = "{}\n";
      // The release config sits where the package rows' --dir and --config say it does.
      const dir = /--dir (\S+) exec/.exec(rowCmd(ws.package[0]))?.[1] ?? ".";
      const cfg = /--config (\S+)/.exec(rowCmd(ws.package[0]))[1];
      files[path.posix.normalize(path.posix.join(ws.dir, dir, cfg))] = "export default {};\n";
    }
    const features = cmds.map((c) => /--features (\S+)/.exec(c)?.[1]).find(Boolean);
    workspaces[ws.id] = {
      ...(features ? { features: features.split(",") } : {}),
      ...(ws.one_pass ? { onePass: true } : {}),
      ...(ws.systems && !/(^|\/)(windows|winadmin)$/.test(ws.dir) ? { systems: ws.systems } : {}),
    };
  }
  files["right-release.standard.json"] = JSON.stringify({ ...(gate.env ? { env: gate.env } : {}), workspaces });
  return files;
}
// END appFromGate

// The row the app committed, from what sync writes: sync adds the shipped feature to a Tauri desktop's cargo rows.
const withoutShipped = (step) => {
  const strip = (cmd) => cmd.replace(/ --features tauri\/custom-protocol(?:,(\S+))?/, (_, rest) => (rest ? ` --features ${rest}` : ""));
  return typeof step === "string" ? strip(step) : { ...step, cmd: strip(step.cmd) };
};

for (const app of ["heardright", "pulse", "coderight"]) {
  test(`a copy of ${app}'s committed gate.json: sync has no blocker, keeps every app check and env, and differs in the lock rows and the shipped feature only`, () => {
    const old = JSON.parse(fs.readFileSync(path.join(APP_GATES, `${app}.gate.json`), "utf8"));
    const r = syncedRepo(appFromGate(old));
    try {
      assert.deepEqual(r.plan.blockers, [], `${app}: no blocker`);
      const gate = r.gate;
      // Checks: the app's own, as committed; fmt rows for the same workspaces; the lock rows, which checked nothing, gone.
      const isOwn = (c) => !/^(?:fmt|lock|typecheck)-/.test(c.id) && !c.standard;
      assert.deepEqual(gate.checks.filter(isOwn), old.checks.filter(isOwn), `${app}: app checks`);
      assert.equal(gate.checks.filter((check) => /^typecheck-/.test(check.id)).length, 1, `${app}: the existing TypeScript check moves to preflight exactly once`);
      // RK-04: the committed copy predates the floor; the sync adds exactly the one marker RustRight reads, first.
      assert.equal(old.checks.some((c) => c.standard), false, `${app}: the fixture predates the marker`);
      assert.deepEqual(gate.checks[0], { id: "standard", standard: true }, `${app}: the standard check is first`);
      assert.equal(gate.checks.filter((c) => c.standard || c.id === "standard").length, 1, `${app}: one standard check`);
      // The one_pass report lists exactly the workspaces that still lint in a separate clippy row, in id order.
      assert.deepEqual(r.plan.onePassCandidates.map((c) => c.id), old.workspaces.filter((w) => !w.one_pass).map((w) => w.id).sort(), `${app}: one_pass candidates`);
      assert.deepEqual(r.plan.onePassCandidates.map((c) => c.id), gate.workspaces.filter((w) => !w.one_pass).map((w) => w.id).sort(), `${app}: candidates are the generated separate-clippy workspaces`);
      assert.deepEqual(gate.checks.filter((c) => /^fmt-/.test(c.id)).map((c) => c.id).sort(), old.checks.filter((c) => /^fmt-/.test(c.id)).map((c) => c.id).sort(), `${app}: fmt rows`);
      assert.deepEqual(gate.checks.filter((c) => /^lock-/.test(c.id)).map((c) => c.id), gate.workspaces.map((w) => `lock-${w.id}`));
      assert.deepEqual(gate.env, old.env);
      assert.deepEqual(gate.fingerprints, old.fingerprints);
      assert.deepEqual(gate.workspaces.map((w) => w.id), old.workspaces.map((w) => w.id), `${app}: workspaces`);
      for (const was of old.workspaces) {
        const now = gate.workspaces.find((w) => w.id === was.id);
        assert.equal(now.dir, was.dir);
        assert.deepEqual(now.systems, was.systems, `${was.id}: systems`);
        assert.equal(now.one_pass, was.one_pass, `${was.id}: one_pass`);
        assert.deepEqual((now.setup ?? []).map((s) => [s.cmd, s.outputs]), (was.setup ?? []).map((s) => [s.cmd, s.outputs]), `${was.id}: setup`);
        const tauri = was.setup !== undefined || was.package !== undefined;
        for (const stage of ["b", "build", "tests", "package"]) {
          const retained = (was[stage] ?? []).filter((step) => stage !== "b" || !/\btsc --noEmit$/.test(rowCmd(step)));
          assert.deepEqual((now[stage] ?? []).map(withoutShipped), retained, `${was.id}.${stage}: other commands are preserved`);
          // A Tauri desktop's own cargo rows build the embedded front end; no other workspace's row names the feature.
          for (const step of now[stage] ?? []) {
            const cmd = rowCmd(step);
            assert.equal(/custom-protocol/.test(cmd), tauri && /\bcargo (?:build|test|clippy)\b/.test(cmd), `${was.id}.${stage}: ${cmd}`);
          }
        }
      }
      assert.ok(gate.workspaces.some((w) => /custom-protocol/.test(JSON.stringify(w.build))), `${app}: a desktop build row carries tauri/custom-protocol`);
      assert.deepEqual(planRepoSync(r.repo).actions, [], `${app}: a second sync writes nothing`);
    } finally { r.cleanup(); }
  });
}

// ---- The standard marker is mandatory (RK-04) ----
test("every sync writes the standard check first; a missing, altered or duplicated marker is drift, never kept; --include-standard-floor changes nothing", () => {
  const marker = { id: "standard", standard: true };
  const audit = { id: "audit", dir: ".", reads: ["Cargo.lock"], cmd: "cargo deny check" };
  const bare = syncedRepo(onePassFiles());
  try {
    assert.deepEqual(bare.gate.checks[0], marker, "no flag, no prior marker: it is written");
    assert.equal(bare.gate.checks.filter((c) => c.standard).length, 1);
    assert.deepEqual(planRepoSync(bare.repo).actions, [], "a second sync writes nothing");
    assert.deepEqual(planRepoSync(bare.repo, { includeStandardFloor: true }).actions, [], "the legacy flag changes nothing");
  } finally { bare.cleanup(); }

  const withMarker = syncedRepo(onePassFiles({ "gate.json": JSON.stringify({ checks: [audit, marker] }) }));
  try {
    assert.deepEqual(withMarker.gate.checks[0], marker, "the marker is the first check");
    assert.ok(withMarker.gate.checks.some((c) => c.id === "audit"), "the app's own check is kept");
    assert.equal(withMarker.gate.checks.filter((c) => c.standard).length, 1);
    assert.deepEqual(planRepoSync(withMarker.repo).actions, [], "a second sync writes nothing");

    // Removed, altered (a command of its own, a narrowed scope, the flag off) or doubled: each is drift a check refuses.
    const gatePath = path.join(withMarker.repo, "gate.json");
    const good = JSON.parse(fs.readFileSync(gatePath, "utf8"));
    const rest = good.checks.filter((c) => !c.standard);
    const tampered = {
      missing: [...rest],
      "own command": [{ id: "standard", standard: true, cmd: "true" }, ...rest],
      "narrowed reads": [{ id: "standard", standard: true, reads: ["Cargo.toml"] }, ...rest],
      "flag off": [{ id: "standard", standard: false }, ...rest],
      "renamed": [{ id: "std", standard: true }, ...rest],
      "not first": [...rest, marker],
      doubled: [marker, marker, ...rest],
    };
    for (const [what, checks] of Object.entries(tampered)) {
      fs.writeFileSync(gatePath, `${JSON.stringify({ ...good, checks }, null, 2)}\n`);
      const plan = planRepoSync(withMarker.repo);
      assert.equal(plan.clean, false, `${what}: a check run refuses`);
      const fixed = JSON.parse(plan.actions.find((a) => a.file === "gate.json").content);
      assert.deepEqual(fixed.checks, good.checks, `${what}: sync restores the canonical marker and keeps every other check`);
    }
  } finally { withMarker.cleanup(); }
});

// ---- The output does not depend on the machine ----
test("sync keeps Go QA and offline setup when repairing preflight in Go-only and mixed apps", (t) => {
  const setup = [{ cmd: "pnpm install --offline --frozen-lockfile --ignore-scripts", reads: ["package.json", "pnpm-lock.yaml"] }];
  const go = { id: "go", dir: ".", kind: "go", toolchain: "go1.27.5", reads: ["go.mod", "cmd"], tests: ["go test ./cmd/..."] };
  const lint = { id: "lint", cmd: "pnpm lint", reads: ["src"] };
  const files = {
    "gate.json": JSON.stringify({ setup, checks: [lint, { id: "standard", standard: true, cmd: "true" }], workspaces: [go] }),
    "go.mod": "module sample\ngo 1.27\n", "cmd/main.go": "package main\nfunc main() {}\n",
    "src/example.ts": "export {};\n", "package.json": "{}", "pnpm-lock.yaml": "lockfileVersion: '9.0'\n",
  };
  for (const input of [files, { ...files, "api/Cargo.toml": pkg("api"), "api/Cargo.lock": lock("api"), "api/src/lib.rs": "pub fn f() {}\n" }]) {
    const { repo, gate, cleanup } = syncedRepo(input);
    t.after(cleanup);
    assert.deepEqual(gate.checks[0], { id: "standard", standard: true });
    assert.equal(gate.checks.filter((c) => c.standard).length, 1);
    assert.deepEqual(gate.checks.find((c) => c.id === "lint"), lint);
    assert.deepEqual(gate.setup, setup);
    assert.deepEqual(gate.workspaces.find((w) => w.id === "go"), go);
    assert.equal(gate.workspaces.some((w) => w.id === "api"), "api/Cargo.lock" in input);
    assert.deepEqual(planRepoSync(repo).actions, []);
  }
});

test("Tauri preflight deduplicates shared frontend installs and preserves custom root setup", (t) => {
  const custom = { cmd: "node prepare-contract.mjs", reads: ["contract.json"], outputs: ["contract-generated"] };
  const repo = pulseShapedRepo({
    "core/Cargo.toml": pkg("pulse-core", '\n[dependencies]\nhub = { path = "../hub/src-tauri" }\n'),
    "gate.json": JSON.stringify({ checks: [{ id: "standard", standard: true }], setup: [custom] }),
    "contract.json": "{}\n", "prepare-contract.mjs": "// source generator\n",
  });
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const plan = planRepoSync(repo);
  assert.deepEqual(plan.blockers, []);
  const gate = JSON.parse(plan.actions.find((action) => action.file === "gate.json").content);
  assert.equal(gate.checks.filter((check) => check.id === "typecheck-hub").length, 1);
  assert.equal(gate.setup.filter((step) => /pnpm .*install/.test(step.cmd)).length, 1);
  assert.ok(gate.setup.some((step) => JSON.stringify(step) === JSON.stringify(custom)));
  assert.equal(gate.workspaces.flatMap((workspace) => workspace.b).some((step) => /tsc --noEmit/.test(typeof step === "string" ? step : step.cmd)), false);
});

test("Tauri preflight refuses generated dependency types and conflicting root setup before replacing declarations", (t) => {
  for (const [name, extra, message] of [
    ["generated types", { "hub/package.json": JSON.stringify({ name: "hub", devDependencies: { typescript: "6.0.0" }, dependencies: { shared: "workspace:*" } }), "hub/packages/shared/package.json": JSON.stringify({ name: "shared", types: "dist/index.d.ts" }), "hub/pnpm-workspace.yaml": "packages:\n  - packages/*\n" }, /uncommitted declarations/],
    ["project references", { "hub/tsconfig.json": JSON.stringify({ references: [{ path: "../shared" }] }) }, /project references/],
    ["conflicting setup", { "gate.json": JSON.stringify({ checks: [{ id: "standard", standard: true }], setup: [{ cmd: "node custom-install.mjs", reads: ["hub/package.json"], outputs: ["hub/node_modules"] }] }) }, /root setup command conflicts/],
  ]) {
    const repo = pulseShapedRepo(extra);
    t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
    const before = fs.existsSync(path.join(repo, "gate.json")) ? fs.readFileSync(path.join(repo, "gate.json"), "utf8") : null;
    const plan = planRepoSync(repo);
    assert.ok(plan.blockers.some((row) => message.test(row.message)), `${name}: explicit unmet preflight requirement`);
    assert.equal(plan.actions.some((action) => action.file === "gate.json"), false, `${name}: no incomplete replacement`);
    assert.equal(fs.existsSync(path.join(repo, "gate.json")) ? fs.readFileSync(path.join(repo, "gate.json"), "utf8") : null, before);
  }
});

test("a gate.json checked out with CRLF line endings (core.autocrlf) is the same file: sync writes nothing", () => {
  const r = syncedRepo(tauriSidecarFiles());
  try {
    const file = path.join(r.repo, "gate.json");
    fs.writeFileSync(file, fs.readFileSync(file, "utf8").replace(/\n/g, "\r\n"));
    assert.deepEqual(planRepoSync(r.repo).actions.map((a) => a.file).filter((f) => f === "gate.json"), [], "CRLF alone is not a change");
  } finally { r.cleanup(); }
});

test("the render never runs Cargo: a Cargo on PATH that records its call is never called, and the plan is the same", () => {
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
  const plan = planRepoSync(repo, { syncGate: false, syncDoors: true });
  applyRepoSync(plan);
  assert.deepEqual(JSON.parse(fs.readFileSync(path.join(repo, "package.json"))).scripts, {
    ...scripts, check: "rightkit-gate --to preflight --commit HEAD",
    lint: "pnpm exec rightkit-gate --to preflight --workspace hub",
    compile: "rightkit-gate --to compile --commit abc --workspace hub --workspace qa",
    ci: "rightkit-gate --to ci", remote: "rightkit-gate --to ci-only --commit HEAD",
  });
  assert.deepEqual(planRepoSync(repo, { syncGate: false, syncDoors: true }).actions, []);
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
  const plan = planRepoSync(repo, { syncGate: false, syncDoors: true });
  assert.equal(plan.actions.some((a) => a.file === "package.json"), false);
  for (const name of Object.keys(scripts)) {
    assert.ok(plan.blockers.some((b) => b.file === "package.json" && b.message.includes(name)), name);
  }
});
