import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { applyRepoSync, COMPILER_WRAPPER_NAMES, normalizeCargoProfilesText, planRepoSync } from "./app-sync.mjs";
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
      ...pair("pnpm --dir .. exec tsc --noEmit"),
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
    assert.deepEqual(gate.checks.filter((c) => /^lock-/.test(c.id)).map((c) => c.id).sort(), gate.workspaces.map((w) => `lock-${w.id}`).sort(), "STANDARD R1: one lock check per workspace");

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
      "workspaces.hub.typo is not a key sync reads (features, extraB, systems, onePass, outputs)",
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
    const gate = JSON.parse(written["gate.json"]);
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

// ---- Tauri sidecar app (M1, M2): bundles a sidecar and resources the commit does not have ----
function tauriSidecarFiles(extra = {}) {
  return {
    "package.json": JSON.stringify({ name: "web", private: true, devDependencies: { vite: "8.0.0" } }),
    "pnpm-lock.yaml": "lockfileVersion: '9.0'\n",
    "index.html": "<!doctype html>\n",
    "src/main.ts": "export {};\n",
    "right-release.config.json": JSON.stringify({ sidecars: [{ kind: "command", dest: "src-tauri/binaries/side" }] }) + "\n",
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

test("I19: a bundled file the commit lacks and no release config stages is a blocker, with a config or without one", () => {
  for (const [files, why] of [
    [tauriSidecarFiles({ "right-release.config.json": "{}\n" }), /is not staged by any sidecar dest in right-release\.config\.json/],
    [tauriSidecarFiles({ "right-release.config.json": JSON.stringify({ sidecars: [{ kind: "command", dest: "src-tauri/binaries/other" }] }) }), /is not staged by any sidecar dest in right-release\.config\.json/],
  ]) {
    const r = syncedRepo(files);
    try {
      const i19 = r.plan.blockers.filter((b) => b.rule === "I19-tauri-asset");
      assert.equal(i19.length, 1, JSON.stringify(r.plan.blockers));
      assert.match(i19[0].message, why);
      assert.match(i19[0].message, /src-tauri\/binaries\/side/);
    } finally { r.cleanup(); }
  }
  const staged = syncedRepo(tauriSidecarFiles({ "right-release.config.json": JSON.stringify({ sidecars: [{ kind: "command", dest: "src-tauri/binaries/side-x86_64-pc-windows-msvc.exe" }] }) }));
  try { assert.deepEqual(staged.plan.blockers.filter((b) => b.rule === "I19-tauri-asset"), [], "a dest named after the externalBin with its target triple stages it"); } finally { staged.cleanup(); }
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
    "app/right-release.config.mjs": "export default { sidecars: [{ kind: \"cargo-bin\", dest: \"src-tauri/binaries/engine\" }] };\n",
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

// ---- outputs: the final outputs an app declares, put on the rows that make them ----
test("outputs go on the build rows and on the package row, a path with systems only where the row runs on those systems", () => {
  const r = syncedRepo(tauriSidecarFiles({
    "right-release.standard.json": JSON.stringify({
      workspaces: {
        "src-tauri": {
          outputs: {
            build: [{ path: "release/desk.exe", systems: ["windows"] }, { path: "release/desk", systems: ["macos", "linux"] }, "release/shared.txt"],
            package: [{ path: "release/bundle/desk-setup.exe", systems: ["windows"] }],
          },
        },
      },
    }),
  }));
  try {
    const ws = r.gate.workspaces.find((w) => w.id === "src-tauri");
    const build = "cargo build --workspace --locked --release";
    assert.deepEqual(ws.build, [
      { cmd: WIN(build), systems: ["windows"], outputs: ["release/desk.exe", "release/shared.txt"] },
      { cmd: UNIX(build), systems: ["macos", "linux"], outputs: ["release/desk", "release/shared.txt"] },
    ]);
    const pkgRows = ws.package.map((s) => [s.cmd.replace(/^pnpm --dir \.\. exec right-release /, ""), s.systems, s.outputs]);
    assert.deepEqual(pkgRows, [
      ["stage-sidecar --config right-release.config.json --target x86_64-pc-windows-msvc", ["windows"], undefined],
      ["stage-sidecar --config right-release.config.json --target aarch64-apple-darwin", ["macos"], undefined],
      ["package --config right-release.config.json --platform win", ["windows"], ["release/bundle/desk-setup.exe"]],
      ["package --config right-release.config.json --platform mac", ["macos"], undefined],
    ]);
    for (const stage of [ws.b, ws.tests]) for (const step of stage) assert.equal(step.outputs, undefined, "only build and package rows carry outputs");
    assert.deepEqual(r.plan.blockers, []);
    assert.deepEqual(planRepoSync(r.repo).actions, [], "a second sync writes nothing");
  } finally { r.cleanup(); }

  const plain = syncedRepo(onePassFiles({ "right-release.standard.json": JSON.stringify({ workspaces: { root: { outputs: { build: ["release/a-bin"] } } } }) }));
  try {
    assert.deepEqual(plain.gate.workspaces[0].build, [{ cmd: "cargo build --workspace --locked --release", outputs: ["release/a-bin"] }]);
    assert.equal(plain.gate.workspaces[0].b.some((s) => typeof s === "object"), false);
  } finally { plain.cleanup(); }
});

test("an output sync cannot place, or one that is not a path inside the target folder, is reported and never written", () => {
  const r = syncedRepo(onePassFiles({
    "right-release.standard.json": JSON.stringify({
      workspaces: {
        root: {
          outputs: {
            build: ["release/ok", "/abs/bin", "C:/x/bin", "../up/bin", "", { path: "release/m", systems: ["macos"] }, { path: "release/s", systems: ["solaris"] }, { path: "release/k", other: 1 }],
            package: ["release/pack"],
            publish: ["x"],
          },
        },
      },
    }),
  }));
  try {
    const said = r.plan.blockers.filter((b) => b.rule === "standard-overrides" || b.rule === "outputs-unplaced");
    assert.deepEqual(said.map((b) => b.message).sort(), [
      'workspaces.root.outputs.build has "", which is not a path inside the target folder or { path, systems }',
      'workspaces.root.outputs.build has "../up/bin", which is not a path inside the target folder or { path, systems }',
      'workspaces.root.outputs.build has "/abs/bin", which is not a path inside the target folder or { path, systems }',
      'workspaces.root.outputs.build has "C:/x/bin", which is not a path inside the target folder or { path, systems }',
      'workspaces.root.outputs.build has {"path":"release/k","other":1}, which is not a path inside the target folder or { path, systems }',
      'workspaces.root.outputs.build has {"path":"release/s","systems":["solaris"]}, which is not a path inside the target folder or { path, systems }',
      "workspaces.root.outputs.publish is not a stage sync reads (build, package)",
      "workspace root: outputs.build names release/m for macos, and no build row takes it (a path with systems goes on a row that runs on those systems only)",
      "workspace root: outputs.package names release/pack, and no package row takes it",
    ].sort());
    const written = JSON.stringify(r.gate);
    for (const bad of ["/abs/bin", "C:/x/bin", "../up/bin", "release/s", "release/k", "release/m", "release/pack"]) assert.ok(!written.includes(bad), `${bad} reached gate.json`);
    assert.deepEqual(r.gate.workspaces[0].build, [{ cmd: "cargo build --workspace --locked --release", outputs: ["release/ok"] }]);
  } finally { r.cleanup(); }
});

// ---- The standard marker survives a sync ----
test("a gate.json that carries the standard check keeps it, first, on every sync; --include-standard-floor adds it and nothing else removes it", () => {
  const marker = { id: "standard", standard: true };
  const withMarker = syncedRepo(onePassFiles({ "gate.json": JSON.stringify({ checks: [{ id: "audit", dir: ".", reads: ["Cargo.lock"], cmd: "cargo deny check" }, marker] }) }));
  try {
    assert.deepEqual(withMarker.gate.checks[0], marker, "the marker is the first check");
    assert.ok(withMarker.gate.checks.some((c) => c.id === "audit"), "the app's own check is kept");
    assert.equal(withMarker.gate.checks.filter((c) => c.standard).length, 1);
    assert.deepEqual(planRepoSync(withMarker.repo).actions, [], "a second sync writes nothing");
  } finally { withMarker.cleanup(); }

  const without = syncedRepo(onePassFiles());
  try {
    assert.equal(without.gate.checks.some((c) => c.standard), false, "no marker is added unprompted");
    const flagged = planRepoSync(without.repo, { includeStandardFloor: true });
    const written = JSON.parse(flagged.actions.find((a) => a.file === "gate.json").content);
    assert.deepEqual(written.checks[0], marker);
    applyRepoSync(flagged);
    assert.deepEqual(planRepoSync(without.repo).actions, [], "once written, a sync without the flag keeps it");
  } finally { without.cleanup(); }
});

// ---- The output does not depend on the machine ----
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
