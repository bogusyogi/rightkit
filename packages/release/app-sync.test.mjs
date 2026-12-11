import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { applyRepoSync, compiledCargoRoots, normalizeCargoProfilesText, planRepoSync, workflowTriggers } from "./app-sync.mjs";
import { runSyncCli } from "./app-sync-command.mjs";

const git = (cwd, ...args) => {
  const r = spawnSync("git", args, { cwd, encoding: "utf8", env: { ...process.env, GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@t", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@t" } });
  assert.equal(r.status, 0, r.stderr);
  return r.stdout.trim();
};
const lock = (...names) => `version = 4\n${names.map((n) => `\n[[package]]\nname = "${n}"\nversion = "0.1.0"\n`).join("")}`;
const pkg = (name, extra = "") => `[package]\nname = "${name}"\nversion = "0.1.0"\nedition = "2021"\n${extra}`;

// A Pulse-shaped app: a root workspace, a Tauri hub whose frontend sits above src-tauri, a QA workspace,
// a root release config, and the app's `right-release.standard.json` overrides.
function pulseShapedRepo() {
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
        root: { extraB: ["cargo clippy --workspace --all-targets --features core-extra --locked --release -- -D warnings"] },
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
  return commitFiles(repo, files);
}

function commitFiles(repo, files) {
  for (const [rel, body] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(repo, rel)), { recursive: true });
    fs.writeFileSync(path.join(repo, rel), body);
  }
  git(repo, "init", "-q", "-b", "main");
  git(repo, "add", "-A");
  git(repo, "commit", "-q", "-m", "fixture");
  return repo;
}

// A repository made from `files`, synced once; returns the repository, its parsed gate.json and the plan of that sync.
function syncedRepo(files) {
  const repo = commitFiles(fs.mkdtempSync(path.join(os.tmpdir(), "rk-app-sync-")), files);
  const plan = planRepoSync(repo);
  applyRepoSync(plan);
  git(repo, "add", "-A");
  const gatePath = path.join(repo, "gate.json");
  return { repo, plan, gate: fs.existsSync(gatePath) ? JSON.parse(fs.readFileSync(gatePath, "utf8")) : null, cleanup: () => fs.rmSync(repo, { recursive: true, force: true }) };
}

const quiet = { out: () => {}, err: () => {} };

// M1: a Tauri workspace's cargo rows come in per-system pairs; the Windows row, unwrapped, is the plain command.
const unwrapWin = (rows) => rows
  .filter((s) => typeof s === "string" || s.systems.includes("windows"))
  .map((s) => (typeof s === "string" ? s : s.cmd.replace(/^set TAURI_CONFIG=\S+&& /, "")));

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
      "cargo clippy --workspace --all-targets --features core-extra --locked --release -- -D warnings",
      "cargo test --workspace --locked --release --no-run --lib --bins --tests",
      "cargo test --workspace --locked --release --doc",
    ]);
    assert.deepEqual(unwrapWin(ws.hub.b), [
      "pnpm --dir .. exec tsc --noEmit",
      "cargo clippy --workspace --features device-link --all-targets --locked --release -- -D warnings",
      "cargo test --workspace --features device-link --locked --release --no-run --lib --bins --tests",
      "cargo test --workspace --features device-link --locked --release --doc",
    ]);
    assert.deepEqual(unwrapWin(ws.hub.build), ["cargo build --workspace --features device-link --locked --release"]);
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
    for (const rel of ["Cargo.toml", "hub/src-tauri/Cargo.toml", "hub/qa-e2e/Cargo.toml"]) {
      assert.match(fs.readFileSync(path.join(repo, rel), "utf8"), /\[profile\.release\]\nstrip = "symbols"\n/, `${rel} carries the Option B table`);
      assert.doesNotMatch(fs.readFileSync(path.join(repo, rel), "utf8"), /lto|codegen-units/);
    }
    assert.match(toolchain, /^components = \["rustfmt", "clippy"\]$/m);

    const again = planRepoSync(repo);
    assert.deepEqual(again.actions.map((a) => [a.file, a.reason]), [], "a second sync writes nothing");
    assert.deepEqual(again.blockers, []);
    assert.equal(runSyncCli(["--check", "--repo", repo], quiet), 0, "sync --check after sync is clean");
  } finally { fs.rmSync(repo, { recursive: true, force: true }); }
});

test("normalizeCargoProfilesText writes exactly strip = \"symbols\" (Option B), keeps comments and an existing panic = \"unwind\", and is idempotent", () => {
  const raw = '[package]\nname = "a"\n\n[profile.release]\n# why unwind\nlto = true\n\n[profile.dev]\nopt-level = 1\n';
  const once = normalizeCargoProfilesText(raw);
  assert.match(once, /\[profile\.release\]\nstrip = "symbols"\n# why unwind\n/);
  assert.doesNotMatch(once, /lto|profile\.dev|panic/);
  assert.equal(normalizeCargoProfilesText(once), once);

  const kept = normalizeCargoProfilesText('[profile.release]\npanic = "unwind"\nopt-level = 3\ncodegen-units = 16\n[dependencies]\nx = "1"\n[profile.release.package.x]\nopt-level = 0\n[profile.release-iterate]\ninherits = "release"\n[profile.test]\ndebug = 2\n');
  assert.equal(kept, '[profile.release]\npanic = "unwind"\nstrip = "symbols"\n\n[dependencies]\nx = "1"\n');
  assert.equal(normalizeCargoProfilesText(kept), kept);

  const added = normalizeCargoProfilesText('[package]\nname = "a"\n');
  assert.equal(added, '[package]\nname = "a"\n\n[profile.release]\nstrip = "symbols"\n');
  assert.equal(normalizeCargoProfilesText('[package]\nname = "a"\n[profile.dev]\nopt-level = 1\n', { ensureRelease: false }), '[package]\nname = "a"\n');
  assert.equal(normalizeCargoProfilesText('[package]\r\nname = "a"\r\n'), '[package]\r\nname = "a"\r\n\r\n[profile.release]\r\nstrip = "symbols"\r\n', "CRLF files stay CRLF");
});

// ---- Tauri sidecar app (M1, M2): bundles a sidecar and resources the commit does not have ----
const TAURI_CLEAR = '{"bundle":{"externalBin":null,"resources":null}}';
const WIN = (cmd) => `set TAURI_CONFIG=${TAURI_CLEAR}&& ${cmd}`;
const UNIX = (cmd) => `TAURI_CONFIG='${TAURI_CLEAR}' ${cmd}`;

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

test("M1: a Tauri workspace bundling a sidecar the commit lacks clears it in every b, build and tests command, per system, and stages it in package before packaging", () => {
  const r = syncedRepo(tauriSidecarFiles());
  try {
    const ws = r.gate.workspaces.find((w) => w.id === "src-tauri");
    assert.ok(ws, "workspace rendered");
    const cmd = (sub, rest) => `cargo ${sub} --workspace ${rest}`;
    const pair = (c) => [{ cmd: WIN(c), systems: ["windows"] }, { cmd: UNIX(c), systems: ["macos", "linux"] }];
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
    assert.deepEqual(r.plan.blockers.filter((b) => b.rule !== "I20-undeclared-env"), []);
    assert.deepEqual(planRepoSync(r.repo).actions, [], "a second sync writes nothing");
  } finally { r.cleanup(); }
});

test("M1: a bundled sidecar the commit has still clears the bundle in every command (every Tauri app), needs no stage-sidecar; the committed resource is read", () => {
  const r = syncedRepo(tauriSidecarFiles({ "src-tauri/binaries/side": "bin" }));
  try {
    const ws = r.gate.workspaces.find((w) => w.id === "src-tauri");
    for (const stage of [ws.b, ws.build, ws.tests]) for (const step of stage) assert.ok(typeof step === "object" && step.cmd.includes("TAURI_CONFIG"), JSON.stringify(step));
    assert.ok(!ws.package.some((s) => s.cmd.includes("stage-sidecar")));
    assert.deepEqual(ws.package.map((s) => s.cmd.replace(/^pnpm --dir \.\. exec right-release /, "")), [
      "package --config right-release.config.json --platform win",
      "package --config right-release.config.json --platform mac",
    ]);
    assert.ok(ws.reads.includes("legal"));
    assert.ok(ws.reads.includes("src-tauri"));
  } finally { r.cleanup(); }
});

test("M1: a workspace limited to one system gets only that system's clearing variant", () => {
  const r = syncedRepo(tauriSidecarFiles({ "right-release.standard.json": JSON.stringify({ workspaces: { "src-tauri": { systems: ["macos"] } } }) }));
  try {
    const ws = r.gate.workspaces.find((w) => w.id === "src-tauri");
    assert.deepEqual(ws.systems, ["macos"]);
    assert.equal(ws.build.length, 1);
    assert.deepEqual(ws.build[0].systems, ["macos"]);
    assert.ok(ws.build[0].cmd.startsWith("TAURI_CONFIG='"));
  } finally { r.cleanup(); }
});

// ---- M3: Option B across the Cargo roots the step list compiles ----
test("M3: every compiled Cargo root gets exactly the Option B table; fixtures and other profile tables are left out", () => {
  const files = {
    "Cargo.toml": '[workspace]\nmembers = ["core"]\nresolver = "2"\n\n[profile.release]\npanic = "unwind"\nlto = "thin"\ncodegen-units = 1\n\n[profile.dev]\nopt-level = 1\n',
    "Cargo.lock": lock("core"),
    "core/Cargo.toml": pkg("core"),
    "core/src/lib.rs": "",
    "second/Cargo.toml": `[workspace]\n\n${pkg("second")}\n[profile.release]\nopt-level = 3\n`,
    "second/Cargo.lock": lock("second"),
    "second/src/lib.rs": "",
    "third/Cargo.toml": `[workspace]\n\n${pkg("third")}`,
    "third/Cargo.lock": lock("third"),
    "third/src/lib.rs": "",
    "spikes/probe/Cargo.toml": `[workspace]\n\n${pkg("probe")}\n[profile.dev]\nopt-level = 1\n`,
    "spikes/probe/Cargo.lock": lock("probe"),
    "spikes/probe/src/lib.rs": "",
  };
  const r = syncedRepo(files);
  try {
    const read = (rel) => fs.readFileSync(path.join(r.repo, rel), "utf8");
    assert.match(read("Cargo.toml"), /\[profile\.release\]\npanic = "unwind"\nstrip = "symbols"\n/);
    assert.doesNotMatch(read("Cargo.toml"), /lto|codegen|profile\.dev/);
    assert.match(read("second/Cargo.toml"), /\[profile\.release\]\nstrip = "symbols"\n$/);
    assert.doesNotMatch(read("second/Cargo.toml"), /opt-level/);
    assert.match(read("third/Cargo.toml"), /\n\[profile\.release\]\nstrip = "symbols"\n$/, "a root without the table gets it");
    assert.equal(read("spikes/probe/Cargo.toml"), files["spikes/probe/Cargo.toml"], "fixtures are not touched");
    assert.deepEqual(r.gate.workspaces.map((w) => w.id).sort(), ["root", "second", "third"]);
    assert.deepEqual(compiledCargoRoots(r.gate.workspaces, new Set(r.plan.info.files), (f) => read(f)).sort(), ["Cargo.toml", "second/Cargo.toml", "third/Cargo.toml"]);
  } finally { r.cleanup(); }
});

// ---- M4: QA harness workspaces ----
test("M4: -e2e, qa-steps and qa/steps harnesses lint and compile their tests here and write an explicit empty tests row", () => {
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

// ---- M5: pins ----
test("M5: rust-toolchain.toml says exactly channel 1.100.1 with rustfmt and clippy in every non-fixture file; a bare file and a fixture pin are reported", () => {
  const r = syncedRepo({
    "Cargo.toml": `[workspace]\n\n${pkg("a")}`,
    "Cargo.lock": lock("a"),
    "src/lib.rs": "",
    "rust-toolchain.toml": '[toolchain]\nchannel = "1.90.0"\ncomponents = ["clippy"]\n',
    "tools/x/rust-toolchain.toml": '[toolchain]\nchannel = "nightly"\n',
    "legacy/rust-toolchain": "stable\n",
    "examples/demo/rust-toolchain.toml": '[toolchain]\nchannel = "1.50.0"\n',
  });
  try {
    const read = (rel) => fs.readFileSync(path.join(r.repo, rel), "utf8");
    assert.equal(read("rust-toolchain.toml"), '[toolchain]\nchannel = "1.100.1"\ncomponents = ["rustfmt", "clippy"]\n');
    assert.equal(read("tools/x/rust-toolchain.toml"), '[toolchain]\nchannel = "1.100.1"\ncomponents = ["rustfmt", "clippy"]\n');
    assert.equal(read("legacy/rust-toolchain"), "stable\n", "a bare file is reported, not rewritten");
    assert.ok(r.plan.blockers.some((b) => b.rule === "P2" && b.file === "legacy/rust-toolchain"));
    assert.ok(r.plan.blockers.some((b) => b.rule === "P2-fixture" && b.file === "examples/demo/rust-toolchain.toml"));
  } finally { r.cleanup(); }
  const none = syncedRepo({ "package.json": "{}\n" });
  try { assert.equal(fs.existsSync(path.join(none.repo, "rust-toolchain.toml")), false, "a repository with no Rust pins none"); } finally { none.cleanup(); }
});

// ---- M6, preserve, one_pass, extraPackage ----
test("M6: --all-features is never emitted, and any in an existing gate.json (even one workspace) is a blocker", () => {
  const files = {
    "Cargo.toml": `[workspace]\n\n${pkg("a")}`,
    "Cargo.lock": lock("a"),
    "src/lib.rs": "",
    "right-release.standard.json": JSON.stringify({ workspaces: { root: { extraB: ["cargo clippy --workspace --all-targets --all-features --locked --release -- -D warnings"], features: ["x"] } } }),
    "gate.json": JSON.stringify({ checks: [], workspaces: [{ id: "root", dir: ".", reads: ["src"], b: ["cargo clippy --workspace --all-targets --all-features --locked --release -- -D warnings"], build: ["cargo build --workspace --locked --release"], tests: [] }] }),
  };
  const r = syncedRepo(files);
  try {
    assert.doesNotMatch(fs.readFileSync(path.join(r.repo, "gate.json"), "utf8"), /--all-features/);
    const found = r.plan.blockers.filter((b) => b.rule === "P4-all-features");
    assert.ok(found.some((b) => b.file === "gate.json"), "the existing gate.json's --all-features is named");
    assert.ok(found.some((b) => b.file === "right-release.standard.json"), "the override's --all-features is named and dropped");
    assert.match(r.gate.workspaces[0].b[0], /^cargo clippy --workspace --features x --all-targets/);
  } finally { r.cleanup(); }
});

test("preserve and app facts: existing workspaces the generator does not produce stay verbatim; onePass drops clippy; extraPackage is appended", () => {
  const hand = { id: "legacy-bridge", dir: "bridge", reads: ["bridge"], b: ["cargo clippy --workspace --locked --release --all-targets -- -D warnings", "cargo test --workspace --locked --release --no-run"], build: ["cargo build --workspace --locked --release"], tests: [] };
  const r = syncedRepo({
    "Cargo.toml": `[workspace]\n\n${pkg("a")}`,
    "Cargo.lock": lock("a"),
    "src/lib.rs": "",
    "bridge/Cargo.toml": pkg("bridge"),
    "bridge/Cargo.lock": lock("bridge"),
    "right-release.standard.json": JSON.stringify({ excludeWorkspaces: ["bridge"], workspaces: { root: { onePass: true, extraPackage: ["node scripts/pack.mjs"] } } }),
    "gate.json": JSON.stringify({ checks: [{ id: "audit", dir: ".", reads: ["Cargo.lock"], cmd: "cargo deny check" }], workspaces: [hand] }),
  });
  try {
    const ws = Object.fromEntries(r.gate.workspaces.map((w) => [w.id, w]));
    assert.deepEqual(ws["legacy-bridge"], hand, "kept verbatim");
    assert.equal(ws.root.one_pass, true);
    assert.deepEqual(ws.root.b, ["cargo test --workspace --locked --release --no-run --lib --bins --tests", "cargo test --workspace --locked --release --doc"], "no clippy step beside one_pass");
    assert.deepEqual(ws.root.package, ["node scripts/pack.mjs"]);
    assert.ok(r.gate.checks.some((c) => c.id === "audit"), "app checks are kept");
    assert.deepEqual(planRepoSync(r.repo).actions, [], "a second sync writes nothing");
  } finally { r.cleanup(); }
});

// ---- M2 on a root package, S6 against a crate's own rustc-env ----
test("M2: a root package reads its manifest, sources and build script; a variable the crate's build.rs sets is not undeclared", () => {
  const r = syncedRepo({
    "Cargo.toml": pkg("app"),
    "Cargo.lock": lock("app"),
    "build.rs": 'fn main() {\n    println!("cargo:rustc-env=APP_STAMP=1");\n    println!("cargo:rerun-if-changed=assets/schema.json");\n}\n',
    "assets/schema.json": "{}\n",
    "src/main.rs": 'const S: &str = include_str!("../assets/schema.json");\nconst T: &str = env!("APP_STAMP");\nfn main() { let _ = (S, T); }\n',
    "tests/it.rs": "",
  });
  try {
    const ws = r.gate.workspaces[0];
    for (const want of ["Cargo.toml", "Cargo.lock", "src", "build.rs", "tests", "assets/schema.json"]) assert.ok(ws.reads.includes(want), `${want} in ${ws.reads.join(", ")}`);
    assert.equal(ws.b.some((s) => / --lib\b/.test(s)), false, "no --lib in a workspace with no library");
    assert.deepEqual(r.plan.blockers.filter((b) => b.rule === "I20-undeclared-env"), []);
  } finally { r.cleanup(); }
});

// ---- R3, C1/C2 ----
test("workflowTriggers reads on: as the checker does, and C1/C2 refuse push, pull_request and schedule triggers", () => {
  assert.deepEqual([...workflowTriggers("name: x\non:\n  push:\n    branches: [main]\n  schedule:\n    - cron: '0 0 * * *'\n  workflow_dispatch:\n    inputs:\n      expected_sha:\n        type: string\n").on].sort(), ["push", "schedule", "workflow_dispatch"]);
  assert.deepEqual([...workflowTriggers("on: [push, pull_request]\n").on].sort(), ["pull_request", "push"]);
  const dispatch = "on:\n  workflow_dispatch:\n    inputs:\n      expected_sha:\n        type: string\n      expected_tree:\n        type: string\n      request_id:\n        type: string\njobs:\n  go:\n    steps:\n      - run: echo ok\n";
  const r = syncedRepo({
    "Cargo.toml": `[workspace]\n\n${pkg("a")}`, "Cargo.lock": lock("a"), "src/lib.rs": "",
    "gate.json": JSON.stringify({ checks: [], ci: { workflow: "ci.yml", ref: "main" } }),
    ".github/workflows/ci.yml": dispatch.replace("on:\n", "on:\n  schedule:\n    - cron: '0 0 * * *'\n"),
    ".github/workflows/nightly.yml": "on:\n  schedule:\n    - cron: '0 0 * * *'\njobs:\n  b:\n    steps:\n      - run: cargo build --release --locked\n",
    ".github/workflows/lint.yml": "on:\n  push:\njobs:\n  b:\n    steps:\n      - run: echo hello\n",
  });
  try {
    const rules = r.plan.blockers.map((b) => `${b.rule}:${b.file}`).sort();
    assert.ok(rules.includes("C1-trigger:.github/workflows/ci.yml"), rules.join("\n"));
    assert.ok(rules.includes("C2-trigger:.github/workflows/nightly.yml"), rules.join("\n"));
    assert.equal(rules.some((x) => x.endsWith("lint.yml")), false, "a workflow that compiles nothing is not C2's");
  } finally { r.cleanup(); }
});
